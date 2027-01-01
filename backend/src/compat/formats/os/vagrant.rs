//! Vagrant (plan O7): the box catalog at `$AF/api/vagrant/<key>/<boxName>`.
//! The fork has no native Vagrant handler, so the whole segment is answered
//! here.
//!
//! A box is any file deployed with the matrix parameters `box_name`,
//! `box_provider` and `box_version`; the content layer stores them as
//! properties. The catalog lists one version per `box_version`, each with
//! one provider per `box_provider` whose `url` points back under
//! `api/vagrant/<key>/<path>`, which serves the stored file. A name with no
//! such box answers `versions:[]`. Query parameters are ignored, as on the
//! original (OS-025 [LATER]).
//!
//! `GET auth` is the client's credential helper (OS-034): the base64 text
//! `<user>:<credential>`. A bearer caller gets its own token back; a Basic
//! caller gets a derived secret ([`derived_secret`]) that the compat
//! authentication accepts as a Basic password on the Vagrant routes only
//! ([`resolve_derived`]), never as a bearer token, and that stops working
//! when the user's password changes.

use std::collections::BTreeMap;

use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use axum::extract::Request;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks;
use crate::compat::formats::lang::{readable, stored};
use crate::compat::formats::urls;

/// The properties a box carries.
pub const NAME: &str = "box_name";
pub const PROVIDER: &str = "box_provider";
pub const VERSION: &str = "box_version";

/// A deployed box: its stored path, version and provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxFile {
    pub path: String,
    pub version: String,
    pub provider: String,
}

/// Group `(path, key, value)` property rows into boxes; a path lacking a
/// version or provider is not a box.
pub fn boxes(rows: Vec<(String, String, String)>) -> Vec<BoxFile> {
    let mut by_path: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
    for (path, key, value) in rows {
        let entry = by_path.entry(path).or_default();
        match key.as_str() {
            VERSION => entry.0 = entry.0.take().or(Some(value)),
            PROVIDER => entry.1 = entry.1.take().or(Some(value)),
            _ => {}
        }
    }
    by_path
        .into_iter()
        .filter_map(|(path, (v, p))| {
            Some(BoxFile {
                path,
                version: v.filter(|s| !s.is_empty())?,
                provider: p.filter(|s| !s.is_empty())?,
            })
        })
        .collect()
}

/// The URL a provider's box is downloaded from.
pub fn box_url(base: &str, path: &str) -> String {
    let encoded: Vec<String> = path
        .trim_start_matches('/')
        .split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect();
    format!("{base}/{}", encoded.join("/"))
}

/// The catalog document of `name` (`base` = `$AF/api/vagrant/<key>`):
/// versions in ascending order, providers by name.
pub fn catalog(name: &str, base: &str, files: &[BoxFile]) -> Value {
    let mut versions: BTreeMap<&str, Vec<&BoxFile>> = BTreeMap::new();
    for f in files {
        versions.entry(&f.version).or_default().push(f);
    }
    let mut list: Vec<(&str, Vec<&BoxFile>)> = versions.into_iter().collect();
    list.sort_by(|a, b| version_cmp(a.0, b.0));
    let versions: Vec<Value> = list
        .into_iter()
        .map(|(version, mut fs)| {
            fs.sort_by(|a, b| a.provider.cmp(&b.provider).then(a.path.cmp(&b.path)));
            let providers: Vec<Value> = fs
                .iter()
                .map(|f| json!({"name": f.provider, "url": box_url(base, &f.path)}))
                .collect();
            json!({"version": version, "status": "active", "providers": providers})
        })
        .collect();
    json!({"name": name, "versions": versions})
}

/// Dotted versions compared numerically where both parts are numbers.
fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (pa, pb): (Vec<&str>, Vec<&str>) = (a.split('.').collect(), b.split('.').collect());
    for (x, y) in pa.iter().zip(pb.iter()) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            _ => x.cmp(y),
        };
        if ord.is_ne() {
            return ord;
        }
    }
    pa.len().cmp(&pb.len())
}

/// Prefix of a derived Vagrant credential.
pub const DERIVED_PREFIX: &str = "AKVGT";

/// The Vagrant credential derived for a user: keyed with the server secret,
/// bound to the user id and the current password hash (a password change
/// revokes it).
pub fn derived_secret(server_secret: &str, user_id: uuid::Uuid, password_hash: &str) -> String {
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(server_secret.as_bytes()).expect("any key length");
    mac.update(b"arsenal-vagrant-auth\0");
    mac.update(user_id.as_bytes());
    mac.update(b"\0");
    mac.update(password_hash.as_bytes());
    format!(
        "{DERIVED_PREFIX}{}",
        hex::encode(mac.finalize().into_bytes())
    )
}

/// Whether `candidate` is the derived credential (constant-time compare).
pub fn derived_matches(expected: &str, candidate: &str) -> bool {
    expected.len() == candidate.len()
        && expected
            .bytes()
            .zip(candidate.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// The Basic `user:password` of an `Authorization` value when the password
/// has the shape of a derived credential.
pub fn derived_basic(authorization: &str) -> Option<(String, String)> {
    let encoded = authorization
        .strip_prefix("Basic ")
        .or_else(|| authorization.strip_prefix("basic "))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let (user, pass) = text.split_once(':')?;
    pass.starts_with(DERIVED_PREFIX)
        .then(|| (user.to_string(), pass.to_string()))
}

/// The user a Basic credential carrying a derived Vagrant secret stands
/// for; `None` when it is not one or does not match.
async fn derived_user(
    state: &SharedState,
    authorization: &str,
) -> Option<crate::models::user::User> {
    let (user, pass) = derived_basic(authorization)?;
    let user: crate::models::user::User =
        arsenal_store::query_as("SELECT * FROM users WHERE username = $1")
            .bind(&user)
            .fetch_optional(&state.db)
            .await
            .ok()??;
    let locked = crate::services::auth_service::AuthService::is_account_locked(
        user.locked_until,
        chrono::Utc::now(),
    );
    if !user.is_active || locked || user.totp_enabled {
        return None;
    }
    let expected = derived_secret(
        &state.config.jwt_secret,
        user.id,
        user.password_hash.as_deref()?,
    );
    derived_matches(&expected, &pass).then_some(user)
}

/// Swap a derived Vagrant credential for a short-lived access token of its
/// user, so the content and storage sub-requests resolve the same caller.
/// A derived secret is only ever accepted here, as a Basic password on the
/// Vagrant routes; anything else is left for the normal resolution.
async fn exchange_derived(state: &SharedState, request: &mut Request) {
    let Some(authorization) = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
    else {
        return;
    };
    if derived_basic(&authorization).is_none() {
        return;
    }
    let token = match derived_user(state, &authorization).await {
        Some(user) => {
            let auth = crate::services::auth_service::AuthService::new(
                state.db.clone(),
                std::sync::Arc::new(state.config.clone()),
            );
            let exp = chrono::Utc::now() + chrono::Duration::minutes(5);
            auth.generate_access_token_capped(&user, None, None, Some(exp))
                .ok()
                .map(|t| t.access_token)
        }
        None => None,
    };
    if let Some(v) =
        token.and_then(|t| axum::http::HeaderValue::from_str(&format!("Bearer {t}")).ok())
    {
        request.headers_mut().insert(header::AUTHORIZATION, v);
    }
}

/// The credential helper text: base64 of `<user>:<credential>`.
pub fn auth_text(user: &str, credential: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("{user}:{credential}"))
}

/// `GET auth`: the caller's Vagrant credential; `401` anonymous.
async fn auth_helper(state: &SharedState, key: &str, headers: &axum::http::HeaderMap) -> Response {
    let not_found = || ArtifactoryError::not_found("Not Found").into_response();
    let permitted =
        match crate::compat::formats::authz::permit(headers, key, "read", "", not_found).await {
            Ok(p) => p,
            Err(resp) => return resp,
        };
    let Some(user_id) = permitted.user_id else {
        return ArtifactoryError::unauthorized("Unauthorized").into_response();
    };
    let row: Option<(String, Option<String>)> =
        arsenal_store::query_as("SELECT username, password_hash FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some((username, hash)) = row else {
        return ArtifactoryError::unauthorized("Unauthorized").into_response();
    };
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let credential = match (bearer, hash) {
        (Some(token), _) => token.to_string(),
        (None, Some(h)) => derived_secret(&state.config.jwt_secret, user_id, &h),
        (None, None) => {
            return ArtifactoryError::bad_request(
                "No Vagrant credential can be derived for this user: use an access token",
            )
            .into_response()
        }
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain")],
        auth_text(&username, &credential),
    )
        .into_response()
}

fn hosted(rclass: &str) -> bool {
    matches!(rclass, "local" | "federated")
}

// ------------------------------------------------------------------ serve ----

/// Answer a Vagrant request: `GET <boxName>` → the catalog, a path naming a
/// stored file → that file, `PUT <path>;box_*=...` → a deploy.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    mut request: Request,
) -> Result<Response, Box<Request>> {
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "vagrant")
    else {
        return Err(Box::new(request));
    };
    let rest = rest.trim_matches('/');
    if rest == "auth" && request.method() == Method::GET {
        return Ok(auth_helper(state, key, request.headers()).await);
    }
    exchange_derived(state, &mut request).await;
    if !hosted(&repo.rclass) {
        return Ok(ArtifactoryError::not_found("Not Found").into_response());
    }
    let raw = format!("/artifactory/{key}/{rest}");
    let method = request.method().clone();
    let af = urls::Bases::of_request(request.headers(), request.uri()).af;
    if method == Method::PUT {
        return Ok(stored(request, &raw).await);
    }
    if !matches!(method, Method::GET | Method::HEAD) || rest.is_empty() {
        return Ok(
            ArtifactoryError::new(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed")
                .into_response(),
        );
    }
    if let Err(resp) = readable(request.headers(), key).await {
        return Ok(resp);
    }
    let name = urlencoding::decode(rest)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let files = match box_files(state, repo.id, &name).await {
        Ok(f) => f,
        Err(e) => {
            return Ok(ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response())
        }
    };
    // A path that is not a known box name may be a stored box file.
    if files.is_empty() && (rest.contains('/') || rest.ends_with(".box")) {
        let resp = stored(request, &raw).await;
        if resp.status() != StatusCode::NOT_FOUND {
            return Ok(resp);
        }
    }
    // HEAD tells whether the box has deployed versions (OS-034).
    if method == Method::HEAD && files.is_empty() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let base = format!("{af}/api/vagrant/{key}");
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        catalog(&name, &base, &files).to_string(),
    )
        .into_response())
}

/// The boxes named `name` in repository `repo_id`.
async fn box_files(
    state: &SharedState,
    repo_id: uuid::Uuid,
    name: &str,
) -> Result<Vec<BoxFile>, String> {
    let rows: Vec<(String, String, String)> = arsenal_store::query_as(
        "SELECT p.path, p.key, p.value FROM compat_properties p \
         WHERE p.repository_id = $1 AND p.key IN ($3, $4) \
           AND p.path IN (SELECT n.path FROM compat_properties n \
                          WHERE n.repository_id = $1 AND n.key = $5 AND n.value = $2) \
           AND EXISTS (SELECT 1 FROM artifacts a WHERE a.repository_id = $1 \
                       AND a.is_deleted = false AND trim(leading '/' from a.path) = p.path) \
         ORDER BY p.path, p.key, p.value",
    )
    .bind(repo_id)
    .bind(name)
    .bind(VERSION)
    .bind(PROVIDER)
    .bind(NAME)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(boxes(rows))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn row(p: &str, k: &str, v: &str) -> (String, String, String) {
        (p.into(), k.into(), v.into())
    }

    #[test]
    fn boxes_need_version_and_provider() {
        let b = boxes(vec![
            row("a.box", VERSION, "1.0.0"),
            row("a.box", PROVIDER, "virtualbox"),
            row("b.box", VERSION, "2.0"),
            row("c.box", PROVIDER, "libvirt"),
            row("d.box", VERSION, ""),
            row("d.box", PROVIDER, "x"),
        ]);
        assert_eq!(
            b,
            vec![BoxFile {
                path: "a.box".into(),
                version: "1.0.0".into(),
                provider: "virtualbox".into()
            }]
        );
    }

    #[test]
    fn catalog_groups_versions_and_providers() {
        let f = |p: &str, v: &str, pr: &str| BoxFile {
            path: p.into(),
            version: v.into(),
            provider: pr.into(),
        };
        let doc = catalog(
            "epbox",
            "http://h/artifactory/api/vagrant/k",
            &[
                f("boxes/e-1.10.0-v.box", "1.10.0", "virtualbox"),
                f("boxes/e-1.2.0-v.box", "1.2.0", "virtualbox"),
                f("boxes/e-1.2.0-l.box", "1.2.0", "libvirt"),
            ],
        );
        assert_eq!(doc["name"], "epbox");
        let versions = doc["versions"].as_array().unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0]["version"], "1.2.0");
        assert_eq!(versions[1]["version"], "1.10.0");
        assert_eq!(versions[0]["status"], "active");
        assert_eq!(versions[0]["providers"][0]["name"], "libvirt");
        assert_eq!(
            versions[0]["providers"][1]["url"],
            "http://h/artifactory/api/vagrant/k/boxes/e-1.2.0-v.box"
        );
    }

    #[test]
    fn empty_catalog() {
        let doc = catalog("nobox", "b", &[]);
        assert_eq!(doc, json!({"name": "nobox", "versions": []}));
    }

    #[test]
    fn url_encodes_segments() {
        assert_eq!(box_url("b", "/a b/c.box"), "b/a%20b/c.box");
    }

    #[test]
    fn versions_compare_numerically() {
        use std::cmp::Ordering::*;
        assert_eq!(version_cmp("1.10", "1.9"), Greater);
        assert_eq!(version_cmp("1.0", "1.0.1"), Less);
        assert_eq!(version_cmp("a", "b"), Less);
        assert_eq!(version_cmp("2.0", "2.0"), Equal);
    }

    #[test]
    fn derived_secret_is_bound_to_user_and_password() {
        let u = uuid::Uuid::from_u128(7);
        let a = derived_secret("k", u, "h1");
        assert!(a.starts_with(DERIVED_PREFIX));
        assert_eq!(a, derived_secret("k", u, "h1"));
        assert_ne!(a, derived_secret("k", u, "h2"));
        assert_ne!(a, derived_secret("k2", u, "h1"));
        assert_ne!(a, derived_secret("k", uuid::Uuid::from_u128(8), "h1"));
        assert!(derived_matches(&a, &a));
        assert!(!derived_matches(&a, &a[1..]));
    }

    #[test]
    fn derived_basic_only_takes_derived_passwords() {
        let b = |s: &str| {
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(s)
            )
        };
        assert_eq!(
            derived_basic(&b("u:AKVGTabc")),
            Some(("u".into(), "AKVGTabc".into()))
        );
        assert_eq!(derived_basic(&b("u:password")), None);
        assert_eq!(derived_basic("Bearer AKVGTabc"), None);
        assert_eq!(derived_basic("Basic !!"), None);
    }

    #[test]
    fn auth_text_is_base64_user_credential() {
        let t = auth_text("admin", "AKVGTx");
        let d = base64::engine::general_purpose::STANDARD.decode(t).unwrap();
        assert_eq!(d, b"admin:AKVGTx");
    }

    #[test]
    fn hosted_classes() {
        assert!(hosted("local") && hosted("federated") && !hosted("virtual"));
    }
}
