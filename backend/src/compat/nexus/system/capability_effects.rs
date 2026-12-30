//! Capabilities with an effect on request handling (REQ-NEXUS-SECURITY-057,
//! 058; the NXRM2 URLs of REPOS-136..138 read [`Effects::legacy_urls`]).
//!
//! - `defaultrole`: every authenticated principal also holds the role (not
//!   stored on the user) while the capability is enabled and the
//!   `DefaultRole` realm active;
//! - `rutauth`: a request without credentials whose `httpHeader` names a
//!   known active user is authenticated as that user, no password, no
//!   session, while `rutauth-realm` is active;
//! - `LegacyUrlCapability`: the NXRM2 URL prefixes are served.
//!
//! Creating (or enabling) `defaultrole`/`rutauth` adds its realm to the
//! active list, deleting (or disabling) it removes the realm, as Nexus does.
//!
//! The view is read on every authenticated request, so it is cached: a
//! capability or realm write on this replica invalidates it at once, other
//! replicas pick the change up within [`TTL`].

use std::net::IpAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use arsenal_store::StorePool;
use axum::http::HeaderMap;

use crate::api::middleware::auth::AuthExtension;
use crate::api::middleware::rate_limit::CidrRange;
use crate::compat::nexus::security::{realm_tokens, realms};
use crate::models::user::User;
use crate::services::auth_service::AuthService;

use super::capabilities::{self, Capability};

pub const DEFAULT_ROLE_TYPE: &str = "defaultrole";
pub const RUT_AUTH_TYPE: &str = "rutauth";
pub const LEGACY_URL_TYPE: &str = "LegacyUrlCapability";
pub const DEFAULT_ROLE_REALM: &str = "DefaultRole";
pub const RUT_AUTH_REALM: &str = "rutauth-realm";

/// How long another replica's capability write may go unseen.
const TTL: Duration = Duration::from_secs(5);

/// What the enabled capabilities currently change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effects {
    /// The role every authenticated principal holds.
    pub default_role: Option<String>,
    /// The header that names the remote user.
    pub rut_header: Option<String>,
    /// NXRM2 style URLs served.
    pub legacy_urls: bool,
}

/// The realm a capability type owns, if any.
pub fn realm_of(ty: &str) -> Option<&'static str> {
    match ty {
        DEFAULT_ROLE_TYPE => Some(DEFAULT_ROLE_REALM),
        RUT_AUTH_TYPE => Some(RUT_AUTH_REALM),
        _ => None,
    }
}

fn non_empty(cap: &Capability, key: &str) -> Option<String> {
    cap.properties
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The effects of `caps` given the active realm list.
pub fn effects_of(caps: &[Capability], active_realms: &[String]) -> Effects {
    let realm_on = |r: &str| active_realms.iter().any(|a| a == r);
    let enabled = |ty: &str| caps.iter().find(|c| c.ty == ty && c.enabled);
    Effects {
        default_role: enabled(DEFAULT_ROLE_TYPE)
            .filter(|_| realm_on(DEFAULT_ROLE_REALM))
            .and_then(|c| non_empty(c, "role")),
        rut_header: enabled(RUT_AUTH_TYPE)
            .filter(|_| realm_on(RUT_AUTH_REALM))
            .and_then(|c| non_empty(c, "httpHeader")),
        legacy_urls: enabled(LEGACY_URL_TYPE).is_some(),
    }
}

type Cached = Option<(Instant, Arc<Effects>)>;

fn cache() -> &'static RwLock<Cached> {
    static CACHE: RwLock<Cached> = RwLock::new(None);
    &CACHE
}

/// Drop the cached view; the next request reads the tables again.
pub fn invalidate() {
    if let Ok(mut c) = cache().write() {
        *c = None;
    }
}

/// The current effects. A failed read means no effect (fail closed) and is
/// not cached.
pub async fn current(db: &StorePool) -> Arc<Effects> {
    if let Ok(c) = cache().read() {
        if let Some((at, fx)) = c.as_ref() {
            if at.elapsed() < TTL {
                return fx.clone();
            }
        }
    }
    let loaded = async {
        let caps = capabilities::list(db).await?;
        let active = realms::load_active(db).await?;
        Ok::<_, arsenal_store::Error>(effects_of(&caps, &active))
    }
    .await;
    match loaded {
        Ok(fx) => {
            let fx = Arc::new(fx);
            if let Ok(mut c) = cache().write() {
                *c = Some((Instant::now(), fx.clone()));
            }
            fx
        }
        Err(e) => {
            tracing::warn!(error = %e, "nexus: reading capability effects failed");
            Arc::new(Effects::default())
        }
    }
}

/// After a capability of type `ty` was written: its realm joins the active
/// list while it is enabled and leaves it otherwise (`enabled = false` also
/// for a delete), and the cached view is dropped.
pub async fn after_write(
    db: &StorePool,
    ty: &str,
    enabled: bool,
) -> Result<(), arsenal_store::Error> {
    let result = match realm_of(ty) {
        Some(realm) => realms::set_member(db, realm, enabled).await,
        None => Ok(()),
    };
    invalidate();
    result
}

/// `roles` plus the default role, if one is in effect and not already held.
pub fn with_default_role(mut roles: Vec<String>, fx: &Effects) -> Vec<String> {
    if let Some(role) = &fx.default_role {
        if !roles.iter().any(|r| r == role) {
            roles.push(role.clone());
        }
    }
    roles
}

/// What the remote user header decided.
pub enum RutAuth {
    /// No rutauth in effect, or the header is absent.
    NotMine,
    /// The header names no active user.
    Invalid,
    /// Authenticated as this user; the native token for the handlers.
    User(AuthExtension, String),
}

/// The user id carried by `header` in `headers`, if present and non-empty.
fn header_user<'a>(headers: &'a HeaderMap, header: &str) -> Option<&'a str> {
    headers
        .get(header)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The peers allowed to assert the rutauth header: the reverse proxies in
/// `NEXUS_RUTAUTH_TRUSTED_CIDRS` (comma-separated), loopback when unset.
fn rut_trusted_proxies() -> &'static [CidrRange] {
    static TRUSTED: std::sync::OnceLock<Vec<CidrRange>> = std::sync::OnceLock::new();
    TRUSTED.get_or_init(|| {
        parse_trusted(
            std::env::var("NEXUS_RUTAUTH_TRUSTED_CIDRS")
                .ok()
                .as_deref()
                .unwrap_or("127.0.0.0/8,::1/128"),
        )
    })
}

fn parse_trusted(spec: &str) -> Vec<CidrRange> {
    spec.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| match CidrRange::parse(s) {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!(cidr = s, error = %e, "nexus: ignoring a NEXUS_RUTAUTH_TRUSTED_CIDRS entry");
                None
            }
        })
        .collect()
}

/// Whether a request from `peer` may assert the rutauth header: only from a
/// trusted proxy, never without a known peer or on a connector port.
fn rut_peer_trusted(peer: Option<IpAddr>, via_connector: bool, trusted: &[CidrRange]) -> bool {
    !via_connector && peer.is_some_and(|ip| trusted.iter().any(|c| c.contains(ip)))
}

/// Authenticate a request without credentials through the rutauth header.
/// The header is a reverse proxy's assertion: it is honoured only from a
/// peer in `NEXUS_RUTAUTH_TRUSTED_CIDRS`, and that proxy must strip it from
/// client requests.
pub async fn rut_auth(
    auth: &AuthService,
    headers: &HeaderMap,
    peer: Option<IpAddr>,
    via_connector: bool,
) -> RutAuth {
    let fx = current(auth.db()).await;
    let Some(header) = fx.rut_header.as_deref() else {
        return RutAuth::NotMine;
    };
    let Some(name) = header_user(headers, header) else {
        return RutAuth::NotMine;
    };
    if !rut_peer_trusted(peer, via_connector, rut_trusted_proxies()) {
        tracing::warn!(
            target: "security",
            peer = ?peer,
            via_connector,
            "nexus: rutauth header from an untrusted peer ignored"
        );
        return RutAuth::NotMine;
    }
    let user: Option<User> = match arsenal_store::query_as::<_, User>(
        "SELECT * FROM users WHERE username = $1 AND is_active",
    )
    .bind(name)
    .fetch_optional(auth.db())
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::warn!(error = %e, "nexus: resolving a remote user failed");
            return RutAuth::Invalid;
        }
    };
    match user.and_then(|u| realm_tokens::native_identity(auth, u)) {
        Some((ext, native)) => RutAuth::User(ext, native),
        None => RutAuth::Invalid,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Map, Value};

    #[test]
    fn rutauth_only_from_a_trusted_proxy() {
        let trusted = parse_trusted("127.0.0.0/8, ::1/128, bogus");
        assert_eq!(trusted.len(), 2);
        let lo: IpAddr = "127.0.0.1".parse().unwrap();
        let ext: IpAddr = "203.0.113.9".parse().unwrap();
        assert!(rut_peer_trusted(Some(lo), false, &trusted));
        assert!(!rut_peer_trusted(Some(ext), false, &trusted));
        assert!(!rut_peer_trusted(None, false, &trusted));
        assert!(!rut_peer_trusted(Some(lo), true, &trusted));
        assert!(!rut_peer_trusted(Some(lo), false, &[]));
    }

    fn cap(ty: &str, enabled: bool, props: Value) -> Capability {
        let properties = match props {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        Capability {
            id: ty.into(),
            ty: ty.into(),
            enabled,
            notes: None,
            properties,
        }
    }

    fn realms(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn effects_need_an_enabled_capability_and_its_realm() {
        let caps = [
            cap("defaultrole", true, json!({"role": "r1"})),
            cap("rutauth", true, json!({"httpHeader": "X-User"})),
            cap("LegacyUrlCapability", true, json!({})),
        ];
        let all = realms(&["NexusAuthenticatingRealm", "DefaultRole", "rutauth-realm"]);
        assert_eq!(
            effects_of(&caps, &all),
            Effects {
                default_role: Some("r1".into()),
                rut_header: Some("X-User".into()),
                legacy_urls: true,
            }
        );
        // realms off: only the legacy URLs remain
        let none = effects_of(&caps, &realms(&["NexusAuthenticatingRealm"]));
        assert_eq!(none.default_role, None);
        assert_eq!(none.rut_header, None);
        assert!(none.legacy_urls);
        // disabled capabilities have no effect
        let off = [
            cap("defaultrole", false, json!({"role": "r1"})),
            cap("rutauth", false, json!({"httpHeader": "X-User"})),
            cap("LegacyUrlCapability", false, json!({})),
        ];
        assert_eq!(effects_of(&off, &all), Effects::default());
        // an empty property is no effect
        let blank = [cap("rutauth", true, json!({"httpHeader": " "}))];
        assert_eq!(effects_of(&blank, &all).rut_header, None);
    }

    #[test]
    fn owned_realms() {
        assert_eq!(realm_of("defaultrole"), Some("DefaultRole"));
        assert_eq!(realm_of("rutauth"), Some("rutauth-realm"));
        assert_eq!(realm_of("audit"), None);
    }

    #[test]
    fn default_role_is_added_once() {
        let fx = Effects {
            default_role: Some("r1".into()),
            ..Default::default()
        };
        assert_eq!(
            with_default_role(vec!["a".into()], &fx),
            ["a".to_string(), "r1".to_string()]
        );
        assert_eq!(
            with_default_role(vec!["r1".into()], &fx),
            ["r1".to_string()]
        );
        assert!(with_default_role(vec![], &Effects::default()).is_empty());
    }

    #[test]
    fn header_user_trims_and_ignores_empty() {
        let mut h = HeaderMap::new();
        assert_eq!(header_user(&h, "x-user"), None);
        h.insert("x-user", " alice ".parse().unwrap());
        assert_eq!(header_user(&h, "X-User"), Some("alice"));
        h.insert("x-user", "".parse().unwrap());
        assert_eq!(header_user(&h, "X-User"), None);
    }
}
