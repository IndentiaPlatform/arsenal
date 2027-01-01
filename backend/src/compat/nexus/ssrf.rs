//! Nexus SSRF protection (N0.6): the shared host check every outbound target
//! goes through (proxy `remoteUrl`, redirect hops, `GET /v1/security/ssl`,
//! SMTP host, capability and IQ URLs), its instance-wide settings and the
//! `GET|PUT /v1/security/ssrf-protection` endpoints (REQ-NEXUS-SECURITY-032).
//!
//! Rules (spec nexus-repos REQ-018, nexus-security REQ-032/033):
//! - protection off → every host passes;
//! - an allow-listed domain (exact, case-insensitive) passes without a
//!   lookup;
//! - the host must resolve (`Failed to resolve host: <h>`);
//! - every resolved address that is loopback / private / link-local / any-local
//!   and not covered by an allow-listed IP or CIDR is listed in
//!   `Host resolves to private/local IP address(es): <ip> (<kind>), ... To
//!   allow connections, update the SSRF protection settings via the API at
//!   /v1/security/ssrf-protection.`
//!
//! Callers add their own prefix ([`SsrfBlock::message_with`]): `Proxy URL
//! blocked: `, `Certificate retrieval blocked: `, none for e-mail and
//! capabilities.
//!
//! The native SSRF resolver (`services::ssrf_dns`) asks [`split_allowed`] so
//! fetches by the native proxy service honour the same allow-list. That hook
//! is a no-op with the default settings (protection on, empty lists), and it
//! never exempts a cloud-metadata or link-local address through a domain
//! entry or by switching protection off.

use std::net::{IpAddr, SocketAddr};
use std::sync::RwLock;
use std::time::Duration;

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::api::SharedState;
use crate::compat::nexus::error::NexusError;

/// `GET|PUT` path of the settings.
pub const SETTINGS_PATH: &str = "/service/rest/v1/security/ssrf-protection";
/// Key of the settings row in `nexus_settings`.
const SETTINGS_KEY: &str = "ssrf-protection";
/// The sentence Nexus appends to every private-address refusal.
const HINT: &str = "To allow connections, update the SSRF protection settings via the API at \
                    /v1/security/ssrf-protection.";
/// How often a process re-reads the settings other replicas may have changed.
const REFRESH_EVERY: Duration = Duration::from_secs(30);

/// Prefix of the proxy `remoteUrl` refusals (REQ-NEXUS-REPOS-018).
pub const PROXY_PREFIX: &str = "Proxy URL blocked: ";
/// Prefix of the `GET /v1/security/ssl` refusals (REQ-NEXUS-SECURITY-033).
pub const CERTIFICATE_PREFIX: &str = "Certificate retrieval blocked: ";

/// The instance-wide SSRF settings, in the Nexus JSON shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SsrfSettings {
    pub enabled: bool,
    #[serde(default, rename = "allowedIPs")]
    pub allowed_ips: Vec<String>,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

impl Default for SsrfSettings {
    /// Protection on, nothing allow-listed. (A fresh Nexus allow-lists
    /// `localhost`; the spec leaves the default open and the empty list is
    /// the safer one.)
    fn default() -> Self {
        Self {
            enabled: true,
            allowed_ips: Vec::new(),
            allowed_domains: Vec::new(),
        }
    }
}

/// The body of `PUT /ssrf-protection`: every field optional so a missing
/// `enabled` gets Nexus's text instead of a Jackson error.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsInput {
    enabled: Option<bool>,
    #[serde(rename = "allowedIPs")]
    allowed_ips: Option<Vec<String>>,
    allowed_domains: Option<Vec<String>>,
}

/// Why a host is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsrfBlock {
    /// The name does not resolve.
    Unresolvable(String),
    /// These resolved addresses are local/private and not allow-listed.
    Private(Vec<(IpAddr, AddressKind)>),
}

impl SsrfBlock {
    /// The refusal text without a caller prefix.
    pub fn message(&self) -> String {
        match self {
            SsrfBlock::Unresolvable(host) => format!("Failed to resolve host: {host}"),
            SsrfBlock::Private(addrs) => {
                let list = addrs
                    .iter()
                    .map(|(ip, kind)| format!("{} ({})", java_ip(*ip), kind.label()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("Host resolves to private/local IP address(es): {list}. {HINT}")
            }
        }
    }

    /// The refusal text behind a caller prefix (`Proxy URL blocked: ...`).
    pub fn message_with(&self, prefix: &str) -> String {
        format!("{prefix}{}", self.message())
    }
}

/// The address classes Nexus refuses, with the label it prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressKind {
    Loopback,
    Private,
    LinkLocal,
    AnyLocal,
}

impl AddressKind {
    pub fn label(self) -> &'static str {
        match self {
            AddressKind::Loopback => "loopback address",
            AddressKind::Private => "private network address",
            AddressKind::LinkLocal => "link-local address",
            AddressKind::AnyLocal => "any local address",
        }
    }
}

/// The class of `ip` Nexus refuses, `None` for a public address. Private
/// covers RFC 1918, CGNAT (`100.64.0.0/10`) and IPv6 unique-local; IPv4-mapped
/// IPv6 addresses are classified as their IPv4 address.
pub fn classify(ip: IpAddr) -> Option<AddressKind> {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_loopback() {
                Some(AddressKind::Loopback)
            } else if v4.is_unspecified() {
                Some(AddressKind::AnyLocal)
            } else if v4.is_link_local() {
                Some(AddressKind::LinkLocal)
            } else if v4.is_private() || (o[0] == 100 && (o[1] & 0xc0) == 64) {
                Some(AddressKind::Private)
            } else {
                None
            }
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return classify(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            if v6.is_loopback() {
                Some(AddressKind::Loopback)
            } else if v6.is_unspecified() {
                Some(AddressKind::AnyLocal)
            } else if (first & 0xffc0) == 0xfe80 {
                Some(AddressKind::LinkLocal)
            } else if (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfec0 {
                Some(AddressKind::Private)
            } else {
                None
            }
        }
    }
}

/// `InetAddress.getHostAddress()`: IPv6 as eight hex groups without
/// zero compression (`0:0:0:0:0:0:0:1`).
pub fn java_ip(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => v6
            .segments()
            .iter()
            .map(|s| format!("{s:x}"))
            .collect::<Vec<_>>()
            .join(":"),
    }
}

/// True when `entry` (a plain IP or a CIDR) covers `ip`. Entries that are
/// neither (Nexus stores them unvalidated) cover nothing.
fn entry_covers(entry: &str, ip: IpAddr) -> bool {
    let entry = entry.trim();
    let (addr, prefix) = match entry.split_once('/') {
        Some((a, p)) => match p.parse::<u8>() {
            Ok(p) => (a, Some(p)),
            Err(_) => return false,
        },
        None => (entry, None),
    };
    let Ok(net) = addr.trim_matches(['[', ']']).parse::<IpAddr>() else {
        return false;
    };
    let ip = match (net, ip) {
        // An IPv4 entry also covers the IPv4-mapped form of its addresses.
        (IpAddr::V4(_), IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => return false,
        },
        _ => ip,
    };
    match (net, ip) {
        (IpAddr::V4(n), IpAddr::V4(a)) => {
            prefix_match(&n.octets(), &a.octets(), prefix.unwrap_or(32))
        }
        (IpAddr::V6(n), IpAddr::V6(a)) => {
            prefix_match(&n.octets(), &a.octets(), prefix.unwrap_or(128))
        }
        _ => false,
    }
}

/// True when the first `bits` bits of `a` and `b` agree (`bits` beyond the
/// address length never match).
fn prefix_match(a: &[u8], b: &[u8], bits: u8) -> bool {
    let bits = usize::from(bits);
    if bits > a.len() * 8 {
        return false;
    }
    let (full, rest) = (bits / 8, bits % 8);
    if a[..full] != b[..full] {
        return false;
    }
    rest == 0 || {
        let mask = 0xffu8 << (8 - rest);
        a[full] & mask == b[full] & mask
    }
}

impl SsrfSettings {
    /// An allow-listed domain (exact, case-insensitive; brackets of an IPv6
    /// literal ignored).
    pub fn domain_allowed(&self, host: &str) -> bool {
        let host = host.trim_matches(['[', ']']);
        self.allowed_domains
            .iter()
            .any(|d| d.trim().trim_matches(['[', ']']).eq_ignore_ascii_case(host))
    }

    /// An address covered by an allow-listed IP or CIDR.
    pub fn ip_allowed(&self, ip: IpAddr) -> bool {
        self.allowed_ips.iter().any(|e| entry_covers(e, ip))
    }

    /// The decision for `host` resolved to `addrs` (pure; `addrs` empty means
    /// the lookup failed).
    pub fn evaluate(&self, host: &str, addrs: &[IpAddr]) -> Result<(), SsrfBlock> {
        if !self.enabled || self.domain_allowed(host) {
            return Ok(());
        }
        if addrs.is_empty() {
            return Err(SsrfBlock::Unresolvable(host.to_string()));
        }
        let mut refused: Vec<(IpAddr, AddressKind)> = Vec::new();
        for ip in addrs {
            if let Some(kind) = classify(*ip) {
                if !self.ip_allowed(*ip) && !refused.iter().any(|(r, _)| r == ip) {
                    refused.push((*ip, kind));
                }
            }
        }
        if refused.is_empty() {
            Ok(())
        } else {
            Err(SsrfBlock::Private(refused))
        }
    }

    /// The hook's decision for one resolved address of `host` (see
    /// [`split_allowed`]). Link-local (cloud metadata) addresses are exempt
    /// only through an explicit IP/CIDR entry.
    fn exempts(&self, host: &str, ip: IpAddr) -> bool {
        if self.ip_allowed(ip) {
            return true;
        }
        let relaxed = !self.enabled || self.domain_allowed(host);
        relaxed
            && matches!(
                classify(ip),
                Some(AddressKind::Loopback | AddressKind::Private)
            )
    }
}

/// The settings this process enforces (refreshed from `nexus_settings`).
static CURRENT: RwLock<Option<SsrfSettings>> = RwLock::new(None);

/// The settings in force (defaults until the store was read).
pub fn current() -> SsrfSettings {
    CURRENT
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

pub(crate) fn set_current(settings: SsrfSettings) {
    if let Ok(mut g) = CURRENT.write() {
        *g = Some(settings);
    }
}

/// Hook for the native SSRF resolver: splits resolved addresses of `host`
/// into those the Nexus settings exempt and the rest (which the native
/// filter then judges). With the default settings nothing is exempt.
pub fn split_allowed(
    host: &str,
    addrs: impl IntoIterator<Item = SocketAddr>,
) -> (Vec<SocketAddr>, Vec<SocketAddr>) {
    let settings = current();
    addrs
        .into_iter()
        .partition(|sa| settings.exempts(host, sa.ip()))
}

/// Whether the settings open a redirect hop to `url` that the native guard
/// refuses by name or literal address (`localhost`, `127.0.0.1`): an
/// allow-listed domain or protection off (the SSRF resolver still drops a
/// link-local address), or a literal IP the settings exempt. The upstream
/// redirect policy asks this on every hop; with the default settings it
/// admits nothing.
pub fn admits_hop(url: &reqwest::Url) -> bool {
    url.host_str()
        .is_some_and(|host| current().admits_host(host))
}

impl SsrfSettings {
    /// The pure decision of [`admits_hop`] for `host`.
    fn admits_host(&self, host: &str) -> bool {
        let bare = host.trim_matches(['[', ']']);
        match bare.parse::<IpAddr>() {
            Ok(ip) => self.exempts(bare, ip),
            Err(_) => !self.enabled || self.domain_allowed(bare),
        }
    }
}

/// Read the stored settings (defaults when no row exists) and make them the
/// ones this process enforces.
pub async fn load(db: &StorePool) -> Result<SsrfSettings, arsenal_store::Error> {
    let row: Option<serde_json::Value> =
        arsenal_store::query_scalar("SELECT value FROM nexus_settings WHERE key = $1")
            .bind(SETTINGS_KEY)
            .fetch_optional(db)
            .await?;
    let settings: SsrfSettings = row
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    set_current(settings.clone());
    Ok(settings)
}

async fn save(db: &StorePool, settings: &SsrfSettings) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        "INSERT INTO nexus_settings (key, value, updated_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(SETTINGS_KEY)
    .bind(serde_json::to_value(settings).unwrap_or_default())
    .execute(db)
    .await?;
    set_current(settings.clone());
    Ok(())
}

/// Keep the in-process copy in step with the store (other replicas may PUT).
/// Does nothing outside a tokio runtime.
pub fn spawn_refresher(db: StorePool) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    handle.spawn(async move {
        loop {
            if let Err(err) = load(&db).await {
                tracing::debug!(error = %err, "nexus ssrf settings not loaded");
            }
            tokio::time::sleep(REFRESH_EVERY).await;
        }
    });
}

/// The host of `target`: an absolute URL (`http://h:1/p`) or a bare host
/// (`h`, `h:port`, `[::1]`). `None` when there is no host.
pub fn host_of(target: &str) -> Option<String> {
    let target = target.trim();
    if target.contains("://") {
        let url = reqwest::Url::parse(target).ok()?;
        return match url.host()? {
            url::Host::Domain(d) => Some(d.to_string()),
            url::Host::Ipv4(v4) => Some(v4.to_string()),
            url::Host::Ipv6(v6) => Some(v6.to_string()),
        };
    }
    if let Some(rest) = target.strip_prefix('[') {
        return rest.split_once(']').map(|(h, _)| h.to_string());
    }
    if target.matches(':').count() > 1 {
        // A bare IPv6 literal.
        return Some(target.to_string());
    }
    let host = target.split(':').next().unwrap_or_default();
    (!host.is_empty()).then(|| host.to_string())
}

/// The shared check: resolves the host of `target` (URL or host) and judges
/// it against the stored settings.
pub async fn check_host(db: &StorePool, target: &str) -> Result<(), SsrfBlock> {
    let settings = match load(db).await {
        Ok(s) => s,
        Err(_) => current(),
    };
    let Some(host) = host_of(target) else {
        return Err(SsrfBlock::Unresolvable(target.to_string()));
    };
    if !settings.enabled || settings.domain_allowed(&host) {
        return Ok(());
    }
    let addrs = resolve(&host).await;
    settings.evaluate(&host, &addrs)
}

/// Whether the stored settings explicitly open the host of `url` (protection
/// off, an allow-listed domain, or allow-listed addresses) while every
/// address it resolves to is one the settings may exempt: a loopback or
/// private address, never link-local (cloud metadata) or the any-local
/// address. The repository layer uses this to store a proxy remote URL the
/// native guard refuses (`localhost`) when the administrator allowed it in
/// `/v1/security/ssrf-protection`, as Nexus does.
pub async fn opens_native_block(db: &StorePool, url: &str) -> bool {
    let settings = match load(db).await {
        Ok(s) => s,
        Err(_) => current(),
    };
    let Some(host) = host_of(url) else {
        return false;
    };
    let addrs = resolve(&host).await;
    settings_open(&settings, &host, &addrs)
}

/// The pure decision of [`opens_native_block`].
fn settings_open(settings: &SsrfSettings, host: &str, addrs: &[IpAddr]) -> bool {
    if addrs.is_empty() {
        return false;
    }
    let relaxed = !settings.enabled
        || settings.domain_allowed(host)
        || addrs.iter().all(|ip| settings.ip_allowed(*ip));
    relaxed
        && addrs
            .iter()
            .all(|ip| classify(*ip).is_none() || settings.exempts(host, *ip))
}

/// Every address `host` resolves to (a literal resolves to itself); empty
/// when the lookup fails.
async fn resolve(host: &str) -> Vec<IpAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return vec![ip];
    }
    match tokio::net::lookup_host((host, 0)).await {
        Ok(addrs) => {
            let mut out: Vec<IpAddr> = Vec::new();
            for a in addrs {
                if !out.contains(&a.ip()) {
                    out.push(a.ip());
                }
            }
            out
        }
        Err(_) => Vec::new(),
    }
}

/// `GET|PUT /v1/security/ssrf-protection` (privileges gated by
/// `authz::ENDPOINTS`: `nexus:settings:read|update`).
pub fn routes() -> Router<SharedState> {
    Router::new().route(SETTINGS_PATH, get(get_settings).put(put_settings))
}

async fn get_settings(State(state): State<SharedState>) -> Response {
    match load(&state.db).await {
        Ok(settings) => Json(settings).into_response(),
        Err(err) => NexusError::server_text(err.to_string()).into_response(),
    }
}

async fn put_settings(State(state): State<SharedState>, body: Bytes) -> Response {
    let settings = match settings_from_body(&body) {
        Ok(s) => s,
        Err(err) => return err.into_response(),
    };
    match save(&state.db, &settings).await {
        Ok(()) => Json(settings).into_response(),
        Err(err) => NexusError::server_text(err.to_string()).into_response(),
    }
}

/// Parse a PUT body: Jackson texts for malformed JSON, `'enabled' is
/// required` (400, text) when `enabled` is missing; IP entries are stored
/// unvalidated, absent lists are empty.
fn settings_from_body(body: &[u8]) -> Result<SsrfSettings, NexusError> {
    let input: SettingsInput = crate::compat::nexus::json::parse(body)?;
    let Some(enabled) = input.enabled else {
        return Err(NexusError::plain(
            StatusCode::BAD_REQUEST,
            "'enabled' is required",
        ));
    };
    Ok(SsrfSettings {
        enabled,
        allowed_ips: input.allowed_ips.unwrap_or_default(),
        allowed_domains: input.allowed_domains.unwrap_or_default(),
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn settings(enabled: bool, ips: &[&str], domains: &[&str]) -> SsrfSettings {
        SsrfSettings {
            enabled,
            allowed_ips: ips.iter().map(|s| s.to_string()).collect(),
            allowed_domains: domains.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn settings_open_only_explicitly_allowed_local_hosts() {
        let lo = [ip("127.0.0.1"), ip("::1")];
        // Default settings open nothing.
        assert!(!settings_open(&settings(true, &[], &[]), "localhost", &lo));
        // An allow-listed domain opens its loopback/private addresses.
        let s = settings(true, &[], &["localhost"]);
        assert!(settings_open(&s, "localhost", &lo));
        assert!(settings_open(&s, "LOCALHOST", &lo));
        assert!(!settings_open(&s, "other", &lo));
        // ... but never a link-local (metadata) or any-local address.
        assert!(!settings_open(&s, "localhost", &[ip("169.254.169.254")]));
        assert!(!settings_open(&s, "localhost", &[ip("0.0.0.0")]));
        // Unresolvable: nothing to open.
        assert!(!settings_open(&s, "localhost", &[]));
        // Protection off opens private hosts.
        assert!(settings_open(
            &settings(false, &[], &[]),
            "db",
            &[ip("10.0.0.5")]
        ));
        // Allow-listed addresses open a host without a domain entry.
        assert!(settings_open(
            &settings(true, &["10.0.0.0/8"], &[]),
            "db",
            &[ip("10.0.0.5")]
        ));
        assert!(!settings_open(
            &settings(true, &["10.0.0.0/8"], &[]),
            "db",
            &[ip("10.0.0.5"), ip("127.0.0.1")]
        ));
    }

    #[test]
    fn classify_matches_the_nexus_labels() {
        for (addr, kind) in [
            ("127.0.0.1", Some(AddressKind::Loopback)),
            ("127.8.9.1", Some(AddressKind::Loopback)),
            ("::1", Some(AddressKind::Loopback)),
            ("10.1.2.3", Some(AddressKind::Private)),
            ("172.16.0.1", Some(AddressKind::Private)),
            ("192.168.1.1", Some(AddressKind::Private)),
            ("100.64.0.1", Some(AddressKind::Private)),
            ("fd00::1", Some(AddressKind::Private)),
            ("169.254.169.254", Some(AddressKind::LinkLocal)),
            ("fe80::1", Some(AddressKind::LinkLocal)),
            ("0.0.0.0", Some(AddressKind::AnyLocal)),
            ("::", Some(AddressKind::AnyLocal)),
            ("::ffff:127.0.0.1", Some(AddressKind::Loopback)),
            ("93.184.216.34", None),
            ("100.128.0.1", None),
            ("2606:4700::1", None),
        ] {
            assert_eq!(classify(ip(addr)), kind, "{addr}");
        }
    }

    #[test]
    fn java_ip_prints_ipv6_uncompressed() {
        assert_eq!(java_ip(ip("::1")), "0:0:0:0:0:0:0:1");
        assert_eq!(java_ip(ip("fd00::ab")), "fd00:0:0:0:0:0:0:ab");
        assert_eq!(java_ip(ip("10.1.2.3")), "10.1.2.3");
    }

    #[test]
    fn refusal_texts_match_the_spec() {
        let s = SsrfSettings::default();
        let err = s.evaluate("127.0.0.1", &[ip("127.0.0.1")]).unwrap_err();
        assert_eq!(
            err.message_with(PROXY_PREFIX),
            "Proxy URL blocked: Host resolves to private/local IP address(es): 127.0.0.1 \
             (loopback address). To allow connections, update the SSRF protection settings via \
             the API at /v1/security/ssrf-protection."
        );
        let err = s.evaluate("10.1.2.3", &[ip("10.1.2.3")]).unwrap_err();
        assert!(err
            .message()
            .starts_with("Host resolves to private/local IP address(es): 10.1.2.3 (private network address). To allow"));
        let err = s.evaluate("nr-no-such-host.invalid", &[]).unwrap_err();
        assert_eq!(
            err.message_with(CERTIFICATE_PREFIX),
            "Certificate retrieval blocked: Failed to resolve host: nr-no-such-host.invalid"
        );
    }

    #[test]
    fn every_private_address_is_listed_once() {
        let s = SsrfSettings::default();
        let err = s
            .evaluate(
                "localhost",
                &[
                    ip("127.0.0.1"),
                    ip("::1"),
                    ip("127.0.0.1"),
                    ip("93.184.216.34"),
                ],
            )
            .unwrap_err();
        assert!(err.message().starts_with(
            "Host resolves to private/local IP address(es): 127.0.0.1 (loopback address), \
             0:0:0:0:0:0:0:1 (loopback address). To allow"
        ));
    }

    #[test]
    fn public_hosts_pass_and_allow_lists_exempt() {
        let s = SsrfSettings::default();
        assert_eq!(s.evaluate("example.com", &[ip("93.184.216.34")]), Ok(()));
        let s = settings(true, &[], &["LocalHost"]);
        assert_eq!(s.evaluate("localhost", &[ip("127.0.0.1")]), Ok(()));
        assert_eq!(s.evaluate("localhost", &[]), Ok(()));
        let s = settings(true, &["10.0.0.0/8", "::1"], &[]);
        assert_eq!(s.evaluate("h", &[ip("10.9.9.9"), ip("::1")]), Ok(()));
        assert!(s.evaluate("h", &[ip("127.0.0.1")]).is_err());
        let s = settings(false, &[], &[]);
        assert_eq!(s.evaluate("h", &[ip("127.0.0.1")]), Ok(()));
        assert_eq!(s.evaluate("h", &[]), Ok(()));
    }

    #[test]
    fn ip_entries_cover_plain_ips_and_cidrs_and_ignore_garbage() {
        let s = settings(
            true,
            &[
                "198.51.100.0/24",
                "10.0.0.7",
                "ep-not-an-ip",
                "fd00::/8",
                "1.2.3.4/40",
            ],
            &[],
        );
        assert!(s.ip_allowed(ip("198.51.100.200")));
        assert!(!s.ip_allowed(ip("198.51.101.1")));
        assert!(s.ip_allowed(ip("10.0.0.7")));
        assert!(s.ip_allowed(ip("::ffff:10.0.0.7")));
        assert!(!s.ip_allowed(ip("10.0.0.8")));
        assert!(s.ip_allowed(ip("fdab::1")));
        assert!(!s.ip_allowed(ip("1.2.3.4")));
        assert!(entry_covers("0.0.0.0/0", ip("8.8.8.8")));
        assert!(entry_covers("10.0.0.0/9", ip("10.127.0.1")));
        assert!(!entry_covers("10.0.0.0/9", ip("10.128.0.1")));
        assert!(!entry_covers("10.0.0.0/x", ip("10.0.0.1")));
    }

    #[test]
    fn hook_exempts_only_what_the_settings_allow() {
        let sa = |s: &str| SocketAddr::new(ip(s), 0);
        let addrs = [sa("127.0.0.1"), sa("169.254.169.254"), sa("93.184.216.34")];
        let d = SsrfSettings::default();
        assert!(!addrs.iter().any(|a| d.exempts("localhost", a.ip())));
        let s = settings(true, &[], &["localhost"]);
        assert!(s.exempts("localhost", ip("127.0.0.1")));
        assert!(!s.exempts("localhost", ip("169.254.169.254")));
        assert!(!s.exempts("other", ip("127.0.0.1")));
        let off = settings(false, &[], &[]);
        assert!(off.exempts("x", ip("10.0.0.1")));
        assert!(!off.exempts("x", ip("169.254.169.254")));
        let meta = settings(true, &["169.254.169.254"], &[]);
        assert!(meta.exempts("x", ip("169.254.169.254")));
    }

    #[test]
    fn split_allowed_is_a_no_op_with_defaults() {
        // The process-global copy is never written by unit tests.
        let addrs = vec![SocketAddr::new(ip("127.0.0.1"), 0)];
        let (ok, rest) = split_allowed("localhost", addrs.clone());
        assert!(ok.is_empty());
        assert_eq!(rest, addrs);
    }

    #[test]
    fn redirect_hops_follow_the_allow_list() {
        let on = |ips: &[&str], domains: &[&str]| SsrfSettings {
            enabled: true,
            allowed_ips: ips.iter().map(|s| s.to_string()).collect(),
            allowed_domains: domains.iter().map(|s| s.to_string()).collect(),
        };
        let defaults = SsrfSettings::default();
        assert!(!defaults.admits_host("localhost"));
        assert!(!defaults.admits_host("127.0.0.1"));
        assert!(on(&[], &["LocalHost"]).admits_host("localhost"));
        assert!(!on(&[], &["localhost"]).admits_host("example.org"));
        assert!(on(&["127.0.0.0/8"], &[]).admits_host("127.0.0.1"));
        assert!(on(&["::1"], &[]).admits_host("[::1]"));
        // A domain entry never opens a literal metadata address.
        assert!(!on(&[], &["169.254.169.254"]).admits_host("169.254.169.254"));
        let off = SsrfSettings {
            enabled: false,
            ..SsrfSettings::default()
        };
        assert!(off.admits_host("localhost"));
        assert!(off.admits_host("10.0.0.1"));
        assert!(!off.admits_host("169.254.169.254"));
    }

    #[test]
    fn host_of_accepts_urls_and_bare_hosts() {
        assert_eq!(
            host_of("http://127.0.0.1:8081/").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(
            host_of("https://Example.com/a").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of("http://[::1]:80/").as_deref(), Some("::1"));
        assert_eq!(host_of("localhost").as_deref(), Some("localhost"));
        assert_eq!(
            host_of("smtp.example.org:25").as_deref(),
            Some("smtp.example.org")
        );
        assert_eq!(host_of("[fd00::1]:25").as_deref(), Some("fd00::1"));
        assert_eq!(host_of("fd00::1").as_deref(), Some("fd00::1"));
        assert_eq!(host_of("").as_deref(), None);
        assert_eq!(host_of("http://").as_deref(), None);
    }

    #[tokio::test]
    async fn literal_hosts_resolve_to_themselves() {
        assert_eq!(resolve("10.1.2.3").await, vec![ip("10.1.2.3")]);
        assert!(resolve("nr-no-such-host.invalid").await.is_empty());
    }

    #[test]
    fn put_body_rules() {
        assert_eq!(
            settings_from_body(
                br#"{"enabled":false,"allowedIPs":["ep-not-an-ip"],"allowedDomains":["a"]}"#
            )
            .unwrap(),
            settings(false, &["ep-not-an-ip"], &["a"])
        );
        assert_eq!(
            settings_from_body(br#"{"enabled":true}"#).unwrap(),
            SsrfSettings::default()
        );
        let err = settings_from_body(br#"{"allowedIPs":[]}"#).unwrap_err();
        assert_eq!(err.status(), StatusCode::BAD_REQUEST);
        assert!(settings_from_body(b"nope").is_err());
    }

    #[test]
    fn settings_serialize_in_the_nexus_shape() {
        let v = serde_json::to_value(SsrfSettings::default()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"enabled": true, "allowedIPs": [], "allowedDomains": []})
        );
    }
}
