//! Repository configuration rules of the original that the repo layer does
//! not know (task 3.7, hooks H6/H7 in `compat/repos/handlers.rs` and
//! `RepoView::render`):
//!
//! - reserved keys (`auto-trashcan`, `jfrog-support-bundle`,
//!   `release-bundles`, `artifactory-build-info`) are refused (LATER-MISC-005);
//! - `primaryKeyPairRef`/`secondaryKeyPairRef` on any local or virtual, the
//!   virtual `keyPair`, and the remote refusal (LATER-MISC-047, 054);
//! - npm virtual `externalDependencies*` (053), npm local `enforceLayout`
//!   (048), ansible remote `authUrl` (043), docker remote `dockerProjectId`
//!   and composer `vcsGitProvider` (044), remote `clientTlsCertificate` /
//!   `proxy` (037: no proxy store, so always `null`; a certificate reference
//!   is kept when it names an installed certificate ([`certificate`]) and
//!   cleared when that certificate is deleted ([`clear_certificate_refs`],
//!   called by `platform/certificates.rs`)).
//!
//! [`check`] validates a create/update body, [`apply`] stores the accepted
//! values into the compat config (after `model::apply_fields`), [`decorate`]
//! adds the defaults and drops the keys the original does not have.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::model::{PackageType, RClass};

/// Keys the original reserves for its system repositories.
pub const RESERVED_KEYS: [&str; 4] = [
    "auto-trashcan",
    "jfrog-support-bundle",
    "release-bundles",
    "artifactory-build-info",
];

const PRIMARY: &str = "primaryKeyPairRef";
const SECONDARY: &str = "secondaryKeyPairRef";
const KEY_PAIR: &str = "keyPair";
const EXT_REMOTE: &str = "externalDependenciesRemoteRepo";
const AUTH_URL: &str = "authUrl";

/// Keys of other products' versions the original does not have.
const DROPPED: [&str; 3] = [
    "enableDependencyRewrite",
    "enforceStrictLayout",
    "externalDependenciesProjectId",
];

/// The 400 of a reserved key on create, `None` for any other key.
pub fn reserved(key: &str) -> Option<String> {
    RESERVED_KEYS.contains(&key).then(|| {
        format!(
            "error when validating repository name: {key} : Repository key '{key}' is a reserved name"
        )
    })
}

/// A body string field: `Some("")` for an explicit empty string or `null`
/// (both clear), `None` when absent.
fn field<'a>(body: &'a Map<String, Value>, f: &str) -> Option<&'a str> {
    match body.get(f) {
        None => None,
        Some(Value::String(s)) => Some(s.trim()),
        Some(_) => Some(""),
    }
}

fn non_empty<'a>(body: &'a Map<String, Value>, f: &str) -> Option<&'a str> {
    field(body, f).filter(|s| !s.is_empty())
}

/// Facts from outside the body the pure rules need.
#[derive(Debug, Default, Clone)]
pub struct Known {
    pub keypairs: HashSet<String>,
    /// Whether the named `externalDependenciesRemoteRepo` is an existing remote.
    pub ext_remote_exists: bool,
    /// Whether the remote already holds a password.
    pub has_password: bool,
}

fn is_npm_virtual(rclass: RClass, pkg: &PackageType) -> bool {
    rclass == RClass::Virtual && pkg.name == "npm"
}

/// The key-pair reference rules (047, 054).
fn check_keypairs(
    rclass: RClass,
    body: &Map<String, Value>,
    stored: Option<&Map<String, Value>>,
    known: &Known,
) -> Result<(), String> {
    let (p, s) = (field(body, PRIMARY), field(body, SECONDARY));
    if p.is_none() && s.is_none() {
        return Ok(());
    }
    if rclass == RClass::Remote {
        if let Some(p) = p.filter(|p| !p.is_empty()) {
            return Err(format!(
                "Remote repository doesn't support Primary KeyPair. Detected primary keypair config: {p}"
            ));
        }
        if s.is_some_and(|s| !s.is_empty()) {
            return Err("Unable to define secondary KeyPair without primary.".into());
        }
        return Ok(());
    }
    let stored_str = |f: &str| {
        stored
            .and_then(|m| m.get(f))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let primary = match p {
        Some(p) => Some(p).filter(|p| !p.is_empty()),
        None => stored_str(PRIMARY),
    };
    let secondary = match s {
        Some(s) => Some(s).filter(|s| !s.is_empty()),
        None => stored_str(SECONDARY),
    };
    if primary.is_some() && primary == secondary {
        return Err("Unable to set primary KeyPair the same as secondary.".into());
    }
    for name in [non_empty(body, PRIMARY), non_empty(body, SECONDARY)]
        .into_iter()
        .flatten()
    {
        if !known.keypairs.contains(name) {
            return Err(format!("Unable to find KeyPair '{name}'"));
        }
    }
    if secondary.is_some() && primary.is_none() {
        return Err("Unable to define secondary KeyPair without primary.".into());
    }
    Ok(())
}

/// The pure rules of a create (`stored` is `None`) or an update.
pub fn validate(
    rclass: RClass,
    pkg: &PackageType,
    body: &Map<String, Value>,
    stored: Option<&Map<String, Value>>,
    known: &Known,
) -> Result<(), String> {
    check_keypairs(rclass, body, stored, known)?;
    if is_npm_virtual(rclass, pkg)
        && non_empty(body, EXT_REMOTE).is_some()
        && !known.ext_remote_exists
    {
        return Err(format!(
            "Remote repository {} does not exist",
            non_empty(body, EXT_REMOTE).unwrap_or_default()
        ));
    }
    if rclass == RClass::Remote && pkg.name == "ansible" && non_empty(body, AUTH_URL).is_some() {
        let password = non_empty(body, "password").is_some()
            || (known.has_password && field(body, "password").is_none());
        if !password {
            return Err(
                "Ansible remote repository with authUrl configured must also have a password configured"
                    .into(),
            );
        }
    }
    if rclass == RClass::Remote && pkg.name == "composer" {
        if let Some(p) = body.get("vcsGitProvider").filter(|v| !v.is_null()) {
            let ok = p.as_str().is_some_and(|p| {
                crate::compat::formats::types::VCS_GIT_PROVIDERS
                    .contains(&p.to_ascii_uppercase().as_str())
            });
            if !ok {
                return Err("Bad Request".into());
            }
        }
    }
    Ok(())
}

/// Hook H18 (update): the Galaxy offline token of an ansible remote is a
/// `password` sent without any username (in the body or stored). The plain
/// username/password rule keeps nothing in that case, so the token is
/// stored as the native bearer upstream credential; `GET` then reports the
/// redacted password, never the token (REQ-LATER-MISC-043).
pub fn offline_token(
    rclass: RClass,
    pkg: &PackageType,
    body: &Map<String, Value>,
    config: &Map<String, Value>,
) -> Option<Value> {
    if rclass != RClass::Remote || pkg.name != "ansible" {
        return None;
    }
    let token = non_empty(body, "password")?;
    if token == crate::compat::repos::model::REDACTED_PASSWORD {
        return None;
    }
    let username = config
        .get(crate::compat::repos::store::USERNAME_FIELD)
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty());
    username
        .is_none()
        .then(|| serde_json::json!({"auth_type": "bearer", "password": token}))
}

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    crate::error::AppError::Database(e.to_string()).into()
}

/// Hook H6: gather what [`validate`] needs and run it. Runs before the
/// format rules (`formats::types::check`) so its texts win.
pub async fn check(
    state: &SharedState,
    key: &str,
    rclass: RClass,
    pkg: &PackageType,
    body: &Map<String, Value>,
    stored: Option<&Map<String, Value>>,
    has_password: bool,
) -> Result<(), ArtifactoryError> {
    if stored.is_none() {
        if let Some(m) = reserved(key) {
            return Err(ArtifactoryError::bad_request(m));
        }
    }
    let mut known = Known {
        has_password,
        ..Known::default()
    };
    if non_empty(body, PRIMARY).is_some() || non_empty(body, SECONDARY).is_some() {
        known.keypairs = crate::compat::formats::keypairs::names(state).await?;
    }
    if let Some(remote) = non_empty(body, EXT_REMOTE).filter(|_| is_npm_virtual(rclass, pkg)) {
        known.ext_remote_exists = arsenal_store::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM repositories WHERE key = $1 AND repo_type = 'remote')",
        )
        .bind(remote)
        .fetch_one(&state.db)
        .await
        .map_err(db_err)?;
    }
    validate(rclass, pkg, body, stored, &known).map_err(ArtifactoryError::bad_request)
}

fn set_or_clear(config: &mut Map<String, Value>, f: &str, v: Option<&str>) {
    match v {
        Some("") => {
            config.remove(f);
        }
        Some(s) => {
            config.insert(f.into(), Value::String(s.to_string()));
        }
        None => {}
    }
}

/// Store the accepted values of a validated body into `config` (after
/// `model::apply_fields`, which drops keys its templates do not name).
/// `before` is the config before the update (empty on create).
pub fn apply(
    config: &mut Map<String, Value>,
    before: &Map<String, Value>,
    body: &Map<String, Value>,
    rclass: RClass,
    pkg: &PackageType,
) {
    if rclass != RClass::Remote {
        set_or_clear(config, PRIMARY, field(body, PRIMARY));
        set_or_clear(config, SECONDARY, field(body, SECONDARY));
    }
    if rclass == RClass::Virtual {
        // An empty (or null) keyPair in an update leaves the stored name.
        match non_empty(body, KEY_PAIR) {
            Some(k) => {
                config.insert(KEY_PAIR.into(), Value::String(k.to_string()));
            }
            None => match before.get(KEY_PAIR) {
                Some(v) => {
                    config.insert(KEY_PAIR.into(), v.clone());
                }
                None => {
                    config.remove(KEY_PAIR);
                }
            },
        }
    }
    if is_npm_virtual(rclass, pkg) {
        set_or_clear(config, EXT_REMOTE, field(body, EXT_REMOTE));
    }
    if rclass == RClass::Local && pkg.name == "npm" {
        if let Some(b) = body.get("enforceLayout").and_then(Value::as_bool) {
            config.insert("enforceLayout".into(), Value::Bool(b));
        }
    }
    if rclass == RClass::Remote && pkg.name == "ansible" {
        set_or_clear(config, AUTH_URL, field(body, AUTH_URL));
    }
    if rclass == RClass::Remote && pkg.name == "docker" {
        if let Some(Value::String(s)) = body.get("dockerProjectId") {
            config.insert("dockerProjectId".into(), Value::String(s.clone()));
        }
    }
    for f in DROPPED {
        config.remove(f);
    }
    if rclass == RClass::Remote {
        // No proxy store: a proxy reference is dropped. The certificate
        // keeps its stored value here; [`certificate`] applies the body's.
        config.remove("proxy");
        match before.get(CLIENT_CERT) {
            Some(v) => config.insert(CLIENT_CERT.into(), v.clone()),
            None => config.remove(CLIENT_CERT),
        };
    }
}

/// Hook H6b (after [`apply`]): a remote's `clientTlsCertificate` against the
/// installed certificates (`compat_pf_certificates`, the platform wave's
/// store), see [`certificate_ref`].
pub async fn certificate(
    db: &arsenal_store::StorePool,
    config: &mut Map<String, Value>,
    body: &Map<String, Value>,
    rclass: RClass,
) -> Result<(), ArtifactoryError> {
    if rclass != RClass::Remote || !body.contains_key(CLIENT_CERT) {
        return Ok(());
    }
    let installed: HashSet<String> =
        arsenal_store::query_scalar::<_, String>("SELECT alias FROM compat_pf_certificates")
            .fetch_all(db)
            .await
            .map_err(|e| crate::error::AppError::Database(e.to_string()))?
            .into_iter()
            .collect();
    certificate_ref(config, body, &installed);
    Ok(())
}

const CLIENT_CERT: &str = "clientTlsCertificate";

/// LATER-MISC-037, update half (wired at R.1 once a certificate store
/// exists): a remote's `clientTlsCertificate` naming an installed alias is
/// stored verbatim; an unknown alias is accepted but nothing is stored, an
/// empty string or `null` clears, an absent field keeps the stored value.
pub fn certificate_ref(
    config: &mut Map<String, Value>,
    body: &Map<String, Value>,
    installed: &HashSet<String>,
) {
    match field(body, CLIENT_CERT) {
        Some(a) if installed.contains(a) => {
            config.insert(CLIENT_CERT.into(), Value::String(a.to_string()));
        }
        Some(_) => {
            config.remove(CLIENT_CERT);
        }
        None => {}
    }
}

/// LATER-MISC-037, delete half: deleting the certificate `alias` clears
/// every repository's reference to it (it reads back `null`). Called from
/// the certificate delete handler that survives the merge (R.1). Returns
/// the number of repositories that referenced it.
pub async fn clear_certificate_refs(
    db: &arsenal_store::StorePool,
    alias: &str,
) -> Result<u64, arsenal_store::Error> {
    let done = arsenal_store::query(
        "UPDATE compat_repo_config SET config = config - 'clientTlsCertificate', \
             updated_at = now() \
         WHERE config->>'clientTlsCertificate' = $1",
    )
    .bind(alias)
    .execute(db)
    .await?;
    Ok(done.rows_affected())
}

/// Hook H7 (in `RepoView::render`): defaults of the keys above, and the keys
/// the original does not have removed.
pub fn decorate(rclass: RClass, pkg: &PackageType, doc: &mut Map<String, Value>) {
    for f in [PRIMARY, SECONDARY] {
        if doc.get(f).is_some_and(|v| v.is_null() || v == "") {
            doc.remove(f);
        }
    }
    for f in DROPPED {
        doc.remove(f);
    }
    match (rclass, pkg.name) {
        (RClass::Local, "npm") => {
            doc.entry("enforceLayout").or_insert(Value::Bool(true));
        }
        (RClass::Virtual, "npm") => {
            doc.entry("externalDependenciesEnabled")
                .or_insert(Value::Bool(false));
            doc.entry("externalDependenciesPatterns")
                .or_insert(Value::Null);
            doc.entry(EXT_REMOTE).or_insert(Value::Null);
        }
        (RClass::Remote, "ansible") => {
            doc.entry(AUTH_URL).or_insert(Value::String(String::new()));
        }
        (RClass::Remote, "docker") => {
            doc.entry("dockerProjectId")
                .or_insert(Value::String(String::new()));
        }
        _ => {}
    }
    if rclass == RClass::Remote {
        doc.entry(CLIENT_CERT).or_insert(Value::Null);
        doc.entry("proxy").or_insert(Value::Null);
    }
}

/// Hook H27 (`compat/repos/handlers.rs::get_one`): the answer to `GET
/// api/repositories/<key>` for a key that does not exist or the caller may
/// not read. The original answers `400` (REQ-REPOS-011 notes it; the project
/// build repository of REQ-LATER-MISC-046 is `400` before its first build).
pub fn missing_repo(key: &str) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!("Repository {key} does not exist"))
}

/// The v2/v3 repository reads keep the `404` of a missing repository
/// (REQ-AF-REPOS-026): [`missing_repo`]'s `400` for `key` becomes that `404`;
/// any other error is returned unchanged.
pub fn v2_missing(e: ArtifactoryError, key: &str) -> ArtifactoryError {
    let h27 = missing_repo(key);
    if e.status == h27.status && e.messages == h27.messages {
        ArtifactoryError::not_found(format!("Repository {key} not found"))
    } else {
        e
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    #[test]
    fn v2_reads_keep_the_404() {
        use axum::http::StatusCode;
        let e = super::v2_missing(super::missing_repo("k"), "k");
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        let other = super::v2_missing(super::ArtifactoryError::bad_request("x"), "k");
        assert_eq!(other.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn a_missing_repository_reads_as_a_bad_request() {
        let r = axum::response::IntoResponse::into_response(missing_repo("abc-build-info"));
        assert_eq!(r.status(), axum::http::StatusCode::BAD_REQUEST);
    }

    use super::*;
    use serde_json::json;
    use RClass::{Local, Remote, Virtual};

    fn pkg(n: &str) -> PackageType {
        PackageType::parse(n).expect("package type")
    }
    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => Map::new(),
        }
    }
    fn known(pairs: &[&str]) -> Known {
        Known {
            keypairs: pairs.iter().map(|s| s.to_string()).collect(),
            ..Known::default()
        }
    }

    #[test]
    fn ansible_offline_token_is_a_bearer_credential() {
        let ans = PackageType::parse("ansible").unwrap();
        let npm = PackageType::parse("npm").unwrap();
        let body = obj(json!({"authUrl": "https://x", "password": "tok"}));
        let none = Map::new();
        assert_eq!(
            offline_token(RClass::Remote, &ans, &body, &none),
            Some(json!({"auth_type": "bearer", "password": "tok"}))
        );
        let named = obj(json!({"username": "u"}));
        assert_eq!(offline_token(RClass::Remote, &ans, &body, &named), None);
        assert_eq!(offline_token(RClass::Remote, &npm, &body, &none), None);
        assert_eq!(offline_token(RClass::Local, &ans, &body, &none), None);
        let redacted = obj(json!({"password": crate::compat::repos::model::REDACTED_PASSWORD}));
        assert_eq!(offline_token(RClass::Remote, &ans, &redacted, &none), None);
        assert_eq!(
            offline_token(RClass::Remote, &ans, &Map::new(), &none),
            None
        );
    }

    #[test]
    fn reserved_keys_are_refused() {
        for k in RESERVED_KEYS {
            let m = reserved(k).expect("reserved");
            assert_eq!(
                m,
                format!("error when validating repository name: {k} : Repository key '{k}' is a reserved name")
            );
        }
        assert!(reserved("auto-trashcan2").is_none());
    }

    #[test]
    fn keypair_rules() {
        let k = known(&["a", "b"]);
        let v = |rc, body: Value, stored: Option<Value>| {
            let s = stored.map(obj);
            validate(rc, &pkg("alpine"), &obj(body), s.as_ref(), &k)
        };
        assert_eq!(
            v(
                Local,
                json!({"primaryKeyPairRef":"a","secondaryKeyPairRef":"a"}),
                None
            )
            .unwrap_err(),
            "Unable to set primary KeyPair the same as secondary."
        );
        assert_eq!(
            v(Local, json!({"primaryKeyPairRef":"x"}), None).unwrap_err(),
            "Unable to find KeyPair 'x'"
        );
        assert_eq!(
            v(Local, json!({"secondaryKeyPairRef":"b"}), None).unwrap_err(),
            "Unable to define secondary KeyPair without primary."
        );
        assert!(v(
            Local,
            json!({"secondaryKeyPairRef":"b"}),
            Some(json!({"primaryKeyPairRef":"a"}))
        )
        .is_ok());
        assert!(v(
            Local,
            json!({"primaryKeyPairRef":"","secondaryKeyPairRef":""}),
            None
        )
        .is_ok());
        assert_eq!(
            v(
                Remote,
                json!({"primaryKeyPairRef":"a","secondaryKeyPairRef":"b"}),
                None
            )
            .unwrap_err(),
            "Remote repository doesn't support Primary KeyPair. Detected primary keypair config: a"
        );
        assert_eq!(
            v(Remote, json!({"secondaryKeyPairRef":"b"}), None).unwrap_err(),
            "Unable to define secondary KeyPair without primary."
        );
        assert!(v(
            Virtual,
            json!({"primaryKeyPairRef":"a","secondaryKeyPairRef":"b"}),
            None
        )
        .is_ok());
    }

    #[test]
    fn npm_virtual_remote_must_exist() {
        let body = obj(json!({"externalDependenciesRemoteRepo":"r"}));
        let mut k = Known::default();
        assert_eq!(
            validate(Virtual, &pkg("npm"), &body, None, &k).unwrap_err(),
            "Remote repository r does not exist"
        );
        k.ext_remote_exists = true;
        assert!(validate(Virtual, &pkg("npm"), &body, None, &k).is_ok());
    }

    #[test]
    fn ansible_auth_url_needs_password() {
        let p = pkg("ansible");
        let mut k = Known::default();
        let only = obj(json!({"authUrl":"https://x"}));
        assert_eq!(
            validate(Remote, &p, &only, None, &k).unwrap_err(),
            "Ansible remote repository with authUrl configured must also have a password configured"
        );
        assert!(validate(
            Remote,
            &p,
            &obj(json!({"authUrl":"https://x","password":"t"})),
            None,
            &k
        )
        .is_ok());
        k.has_password = true;
        assert!(validate(Remote, &p, &only, None, &k).is_ok());
    }

    #[test]
    fn composer_unknown_provider_is_bad_request() {
        let p = pkg("composer");
        let k = Known::default();
        assert_eq!(
            validate(Remote, &p, &obj(json!({"vcsGitProvider":"NOPE"})), None, &k).unwrap_err(),
            "Bad Request"
        );
        assert!(validate(
            Remote,
            &p,
            &obj(json!({"vcsGitProvider":"CUSTOM"})),
            None,
            &k
        )
        .is_ok());
    }

    #[test]
    fn apply_stores_and_clears() {
        let mut c = Map::new();
        let body = obj(json!({"primaryKeyPairRef":"a","secondaryKeyPairRef":"b","keyPair":"a"}));
        apply(&mut c, &Map::new(), &body, Virtual, &pkg("alpine"));
        assert_eq!(c["primaryKeyPairRef"], "a");
        assert_eq!(c["keyPair"], "a");
        let before = c.clone();
        let body = obj(json!({"primaryKeyPairRef":"","secondaryKeyPairRef":"","keyPair":""}));
        c.insert("keyPair".into(), json!(""));
        apply(&mut c, &before, &body, Virtual, &pkg("alpine"));
        assert!(!c.contains_key("primaryKeyPairRef") && !c.contains_key("secondaryKeyPairRef"));
        assert_eq!(c["keyPair"], "a");

        let mut c = Map::new();
        apply(
            &mut c,
            &Map::new(),
            &obj(json!({"primaryKeyPairRef":"a"})),
            Remote,
            &pkg("generic"),
        );
        assert!(c.is_empty());

        let mut c = Map::new();
        let body = obj(json!({"dockerProjectId":"p","clientTlsCertificate":"x","proxy":"y"}));
        c.insert("proxy".into(), json!("y"));
        apply(&mut c, &Map::new(), &body, Remote, &pkg("docker"));
        assert_eq!(c["dockerProjectId"], "p");
        assert!(!c.contains_key("proxy"));

        let mut c = Map::new();
        apply(
            &mut c,
            &Map::new(),
            &obj(json!({"enforceLayout":false})),
            Local,
            &pkg("npm"),
        );
        assert_eq!(c["enforceLayout"], false);
    }

    #[test]
    fn decorate_defaults() {
        let mut d = obj(json!({"primaryKeyPairRef":null,"enforceStrictLayout":false}));
        decorate(Local, &pkg("npm"), &mut d);
        assert!(!d.contains_key("primaryKeyPairRef") && !d.contains_key("enforceStrictLayout"));
        assert_eq!(d["enforceLayout"], true);

        let mut d = Map::new();
        decorate(Virtual, &pkg("npm"), &mut d);
        assert_eq!(d["externalDependenciesEnabled"], false);
        assert!(d["externalDependenciesPatterns"].is_null() && d[EXT_REMOTE].is_null());

        let mut d = Map::new();
        decorate(Remote, &pkg("docker"), &mut d);
        assert_eq!(d["dockerProjectId"], "");
        assert!(d["clientTlsCertificate"].is_null() && d["proxy"].is_null());

        let mut d = Map::new();
        decorate(Remote, &pkg("ansible"), &mut d);
        assert_eq!(d["authUrl"], "");
    }

    #[test]
    fn certificate_ref_keeps_known_aliases_only() {
        let installed: HashSet<String> = ["c1".to_string()].into();
        let mut c = Map::new();
        certificate_ref(
            &mut c,
            &obj(json!({"clientTlsCertificate":"c1"})),
            &installed,
        );
        assert_eq!(c[CLIENT_CERT], "c1");
        // Absent: the stored alias stays.
        certificate_ref(&mut c, &obj(json!({"proxy":"p"})), &installed);
        assert_eq!(c[CLIENT_CERT], "c1");
        // Unknown: accepted, nothing stored (no dangling reference).
        certificate_ref(
            &mut c,
            &obj(json!({"clientTlsCertificate":"nope"})),
            &installed,
        );
        assert!(!c.contains_key(CLIENT_CERT));
        certificate_ref(
            &mut c,
            &obj(json!({"clientTlsCertificate":"c1"})),
            &installed,
        );
        certificate_ref(
            &mut c,
            &obj(json!({"clientTlsCertificate":null})),
            &installed,
        );
        assert!(!c.contains_key(CLIENT_CERT));
        certificate_ref(
            &mut c,
            &obj(json!({"clientTlsCertificate":"c1"})),
            &installed,
        );
        certificate_ref(&mut c, &obj(json!({"clientTlsCertificate":""})), &installed);
        assert!(!c.contains_key(CLIENT_CERT));
    }

    #[tokio::test]
    async fn clear_certificate_refs_nulls_only_that_alias() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let tag = uuid::Uuid::new_v4().simple().to_string();
        let mut ids = Vec::new();
        for (i, alias) in [format!("a{tag}"), format!("b{tag}")].iter().enumerate() {
            let key = format!("lt-cert-{i}-{}", &tag[..8]);
            let id: uuid::Uuid = arsenal_store::query_scalar(
                "INSERT INTO repositories (key, name, format, repo_type, storage_path, upstream_url) \
                 VALUES ($1, $1, 'generic', 'remote', '/tmp/ak-lt-cert', 'https://example.invalid') RETURNING id",
            )
            .bind(&key)
            .fetch_one(&db)
            .await
            .unwrap();
            arsenal_store::query(
                "INSERT INTO compat_repo_config (repository_id, rclass, package_type, config) \
                 VALUES ($1, 'remote', 'generic', jsonb_build_object('clientTlsCertificate', $2::text))",
            )
            .bind(id)
            .bind(alias)
            .execute(&db)
            .await
            .unwrap();
            ids.push(id);
        }
        assert_eq!(
            clear_certificate_refs(&db, &format!("a{tag}"))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            clear_certificate_refs(&db, &format!("a{tag}"))
                .await
                .unwrap(),
            0
        );
        let left: Vec<Option<String>> = arsenal_store::query_scalar(
            "SELECT config->>'clientTlsCertificate' FROM compat_repo_config \
             WHERE repository_id = ANY($1) ORDER BY config->>'clientTlsCertificate' NULLS FIRST",
        )
        .bind(&ids)
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(left, vec![None, Some(format!("b{tag}"))]);
        arsenal_store::query("DELETE FROM repositories WHERE id = ANY($1)")
            .bind(&ids)
            .execute(&db)
            .await
            .unwrap();
    }
}
