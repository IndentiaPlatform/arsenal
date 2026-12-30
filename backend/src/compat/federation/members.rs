//! Federated repositories (plan 11.1; REQ-FEDERATION-003).
//!
//! A federated repository is stored as a **local** repository whose
//! `compat_repo_config.config` holds `members` (`[{url, enabled}]`), the
//! shape `arsenal/wave-core` uses for its attribute mode, so both branches
//! read the same rows. Only the rendering says `federated`
//! ([`crate::compat::repos::model::RepoView::render`]).
//!
//! - A create with `rclass: "federated"`, or `rclass: "local"` with a
//!   `members` array, makes a federated repository. Its member list always
//!   holds this instance's own member `<base>/artifactory/<key>`.
//! - An update (`rclass: "federated"` accepted for a federated repository)
//!   with `members` replaces the list.
//! - Every member other than the own one is checked **before** anything is
//!   stored: its URL must pass the outbound (anti-SSRF) URL policy and
//!   `GET <member base>/api/system/ping` through the SSRF-guarded client
//!   must answer `2xx`. A failure is `400` "Failed to add the following
//!   federated repositories to the federation:" (a create prefixes
//!   "Failed to create repository '<key>'. Details: ") with one line per
//!   failed member.
//!
//! The instance runs federation as a repository *attribute*
//! (REQ-AF-REPOS-001 004 038 039 046; the original's
//! `repositories.federations.attribute.enabled`), and this module is the one
//! owner of the stored member list (review finding A3):
//!
//! - a create refuses a second member on this same instance before anything
//!   else ([`check_create`], `400 "Adding members from same host is not
//!   allowed"`), drops `disableProxy` (always `false`) and stores the
//!   validated list with the self member ([`with_self`], [`to_value`]);
//! - an update that names `members` still has them checked (a refused list
//!   is `400` and leaves the repository as it was), but any accepted update
//!   drops the members ([`drop_members`]): the repository is a plain local
//!   one from then on (also with an unknown member `mode`, a disabled self
//!   member or a description-only body).

use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::compat::error::ArtifactoryError;
use crate::compat::repos::model::{RClass, RepoView};
use crate::compat::self_upstream;

/// The `rclass` wire name.
pub const RCLASS: &str = "federated";
/// Type of a federated repository in `GET api/repositories`.
pub const LIST_TYPE: &str = "FEDERATED";
/// Key of the member list inside the stored config.
pub const MEMBERS_FIELD: &str = "members";
/// How long one member check waits for the member's ping.
const PING_TIMEOUT: Duration = Duration::from_secs(5);
/// Most members one federated repository may list (bounds the pings one
/// request makes, review m11).
pub const MAX_MEMBERS: usize = 50;
/// Status code of a failure line when the member gave no HTTP answer.
const NO_ANSWER: u16 = 0;

/// One member of a federated repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub url: String,
    pub enabled: bool,
}

/// Whether an `rclass` value names a federated repository.
pub fn is_rclass(rclass: &str) -> bool {
    rclass.eq_ignore_ascii_case(RCLASS)
}

/// Whether a stored config belongs to a federated repository.
pub fn is_federated_config(config: &Map<String, Value>) -> bool {
    matches!(config.get(MEMBERS_FIELD), Some(Value::Array(_)))
}

/// Answer to a create naming a second member on this instance.
pub const SAME_HOST: &str = "Adding members from same host is not allowed";

/// The class a federated repository is stored as.
pub fn storage_class() -> RClass {
    RClass::Local
}

/// The URLs of the `members` of a body (entries without a string `url` are
/// skipped).
fn body_member_urls(body: &Map<String, Value>) -> Vec<&str> {
    body.get(MEMBERS_FIELD)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|m| m.get("url").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default()
}

/// The checks of a federated create before its members are validated: a
/// body member that is another repository of this instance (`own_bases`,
/// every base this instance answers on) is refused, and `disableProxy` is
/// dropped from the config.
pub fn check_create(
    config: &mut Map<String, Value>,
    body: &Map<String, Value>,
    key: &str,
    own_bases: &[String],
) -> Result<(), String> {
    let same_host = body_member_urls(body)
        .into_iter()
        .filter_map(|u| self_upstream::self_source(own_bases, u))
        .any(|s| s.key != key);
    if same_host {
        return Err(SAME_HOST.to_string());
    }
    config.remove("disableProxy");
    Ok(())
}

/// An accepted update of a federated repository turns it into a plain local
/// one (attribute mode) unless [`keeps_federation`] holds for its body.
pub fn drop_members(config: &mut Map<String, Value>) {
    config.remove(MEMBERS_FIELD);
}

/// Whether an accepted update keeps the repository federated: the body
/// restates its member list (what the Terraform provider sends on every
/// update, REQ-TF-104), at least one member is enabled, and no member sets a
/// `mode`. A body without `members` (a description-only update), only
/// disabled members, or a member with a `mode` turns it into a plain local
/// repository (REQ-AF-REPOS-046).
pub fn keeps_federation(body: &Map<String, Value>, members: &[Member]) -> bool {
    let Some(Value::Array(raw)) = body.get(MEMBERS_FIELD) else {
        return false;
    };
    let no_mode = raw
        .iter()
        .all(|m| matches!(m.get("mode"), None | Some(Value::Null)));
    no_mode && members.iter().any(|m| m.enabled)
}

/// Whether an update body's `rclass` is acceptable for `view`: its own class,
/// or `federated` for a federated repository.
pub fn update_rclass_ok(view: &RepoView, rclass: &str) -> bool {
    RClass::parse(rclass) == Some(view.rclass) || (is_rclass(rclass) && view.is_federated())
}

/// Refusal of a URL carrying credentials (review m13).
pub const USERINFO_REFUSED: &str =
    "A URL must not contain credentials (user:password@); configure them separately";

/// Whether `url` carries userinfo (`https://u:p@host`): stored, listed and
/// audited in plaintext, so it is refused (review m13).
pub fn has_userinfo(url: &str) -> bool {
    reqwest::Url::parse(url.trim())
        .map(|u| !u.username().is_empty() || u.password().is_some())
        .unwrap_or(false)
}

/// The `members` of a body: an array of objects with a string `url`;
/// `enabled` is a boolean or `"true"`/`"false"` and defaults to `true`.
pub fn parse_members(value: &Value) -> Result<Vec<Member>, String> {
    let items = value
        .as_array()
        .ok_or("Invalid value for 'members': expected an array")?;
    items
        .iter()
        .map(|m| {
            let url = m
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .ok_or("Every member needs a 'url'")?;
            if has_userinfo(url) {
                return Err(USERINFO_REFUSED.to_string());
            }
            let enabled = match m.get("enabled") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(b)) => *b,
                Some(Value::String(s)) if s.eq_ignore_ascii_case("true") => true,
                Some(Value::String(s)) if s.eq_ignore_ascii_case("false") => false,
                Some(_) => return Err("Invalid value for 'enabled': expected a boolean".into()),
            };
            Ok(Member {
                url: url.to_string(),
                enabled,
            })
        })
        .collect()
}

/// Rewrite a create body before its `rclass` is parsed. A federated create
/// (`rclass: "federated"`, or `local` with a `members` array) becomes a
/// local one and yields its parsed members; any other body yields `None`.
pub fn normalize_create(body: &mut Map<String, Value>) -> Result<Option<Vec<Member>>, String> {
    let rclass = body
        .get("rclass")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let federated = is_rclass(rclass)
        || (rclass.eq_ignore_ascii_case("local")
            && matches!(body.get(MEMBERS_FIELD), Some(Value::Array(_))));
    if !federated {
        return Ok(None);
    }
    body.insert("rclass".into(), json!("local"));
    match body.get(MEMBERS_FIELD) {
        None | Some(Value::Null) => Ok(Some(vec![])),
        Some(v) => parse_members(v).map(Some),
    }
}

/// Rewrite an update body of a stored repository before its `rclass` is
/// checked: `federated` names the stored class of a federated repository.
/// Yields the members to store when the repository is federated and the
/// body names `members`.
pub fn normalize_update(
    body: &mut Map<String, Value>,
    stored: &Map<String, Value>,
) -> Result<Option<Vec<Member>>, String> {
    if !is_federated_config(stored) {
        return Ok(None);
    }
    if body
        .get("rclass")
        .and_then(Value::as_str)
        .is_some_and(is_rclass)
    {
        body.insert("rclass".into(), json!("local"));
    }
    match body.get(MEMBERS_FIELD) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_members(v).map(Some),
    }
}

fn trimmed(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Whether two member URLs name the same member (the dedup comparison).
pub fn same_url(a: &str, b: &str) -> bool {
    trimmed(a) == trimmed(b)
}

/// This instance's member URL for repository `key`.
pub fn self_url(artifactory_base: &str, key: &str) -> String {
    format!("{}/{key}", artifactory_base.trim_end_matches('/'))
}

/// Whether `url` is this instance's member for `key`.
pub fn is_self(url: &str, artifactory_base: &str, key: &str) -> bool {
    trimmed(url) == trimmed(&self_url(artifactory_base, key))
}

/// Whether `url` names another repository of this instance.
fn is_same_host(url: &str, artifactory_base: &str) -> bool {
    let base = format!("{}/", trimmed(artifactory_base));
    trimmed(url).starts_with(&base)
}

/// `members` with this instance's own member present (first, enabled, when
/// the body did not name it) and duplicates dropped.
pub fn with_self(members: Vec<Member>, artifactory_base: &str, key: &str) -> Vec<Member> {
    let mut out: Vec<Member> = Vec::with_capacity(members.len() + 1);
    if !members
        .iter()
        .any(|m| is_self(&m.url, artifactory_base, key))
    {
        out.push(Member {
            url: self_url(artifactory_base, key),
            enabled: true,
        });
    }
    for m in members {
        if !out.iter().any(|o| trimmed(&o.url) == trimmed(&m.url)) {
            out.push(m);
        }
    }
    out
}

/// The stored form of a member list.
pub fn to_value(members: &[Member]) -> Value {
    Value::Array(
        members
            .iter()
            .map(|m| json!({ "url": m.url, "enabled": m.enabled }))
            .collect(),
    )
}

/// One failed-member line.
pub fn failure_line(key: &str, url: &str, code: u16, message: &str) -> String {
    format!("repo: {key}, member: {url}, status code: {code}, message: {message}")
}

/// The refusal of a member list: `400` with the failed-member lines, on a
/// create prefixed with the create failure.
pub fn refusal(key: &str, lines: &[String], create: bool) -> ArtifactoryError {
    let body = format!(
        "Failed to add the following federated repositories to the federation:\n{}",
        lines.join("\n")
    );
    let message = if create {
        format!("Failed to create repository '{key}'. Details: {body}")
    } else {
        body
    };
    ArtifactoryError::bad_request(message)
}

/// `url` with its query and fragment dropped, the last path segment
/// dropped when `drop_last` (and there is one), and `tail` appended as
/// path segments. Parsed, so the host never changes (review M7): `None`
/// when `url` is not an absolute URL with a host.
pub fn rebased_url(url: &str, drop_last: bool, tail: &str) -> Option<String> {
    let mut u = reqwest::Url::parse(url.trim()).ok()?;
    u.host_str()?;
    u.set_query(None);
    u.set_fragment(None);
    let mut segs: Vec<String> = u
        .path_segments()?
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if drop_last {
        segs.pop();
    }
    segs.extend(
        tail.split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    );
    u.path_segments_mut().ok()?.clear().extend(&segs);
    Some(u.to_string())
}

/// The ping URL of a member: `<member>/../api/system/ping` (the member URL
/// names a repository under the instance's base URL).
pub fn ping_url(member: &str) -> Option<String> {
    rebased_url(member, true, "api/system/ping")
}

/// Check one remote member: outbound URL policy, then a `2xx` ping through
/// the SSRF-guarded client. `Err((status code, reason))` otherwise.
async fn check_remote(url: &str) -> Result<(), (u16, String)> {
    crate::api::validation::validate_outbound_url(url, "Member URL")
        .map_err(|e| (NO_ANSWER, e.to_string()))?;
    let ping = ping_url(url).ok_or_else(|| (NO_ANSWER, "Invalid member URL".to_string()))?;
    // The URL actually requested is the one the policy checks.
    crate::api::validation::validate_outbound_url(&ping, "Member URL")
        .map_err(|e| (NO_ANSWER, e.to_string()))?;
    let client = crate::services::http_client::base_client_builder()
        .timeout(PING_TIMEOUT)
        .build()
        .map_err(|e| (NO_ANSWER, e.to_string()))?;
    match client.get(ping).send().await {
        Ok(resp) if resp.status().is_success() => Ok(()),
        Ok(resp) => Err((
            resp.status().as_u16(),
            "Member did not answer the ping".into(),
        )),
        Err(e) => Err((NO_ANSWER, unreachable_reason(url, &e))),
    }
}

fn unreachable_reason(url: &str, e: &reqwest::Error) -> String {
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    if e.is_connect() && !host.is_empty() {
        format!("{host}: Name or service not known, or connection refused.")
    } else if e.is_timeout() {
        "Connection timed out.".into()
    } else {
        format!("Member is unreachable: {e}")
    }
}

/// Check every member of `members` for repository `key`; the own member is
/// always accepted and another repository of this instance is refused.
pub async fn validate(
    members: &[Member],
    artifactory_base: &str,
    key: &str,
    create: bool,
) -> Result<(), ArtifactoryError> {
    if members.len() > MAX_MEMBERS {
        return Err(ArtifactoryError::bad_request(format!(
            "A federated repository can have at most {MAX_MEMBERS} members"
        )));
    }
    // Every remote member is pinged at once (review m11): one request
    // waits at most PING_TIMEOUT, not PING_TIMEOUT per member.
    let checks = members
        .iter()
        .filter(|m| !is_self(&m.url, artifactory_base, key))
        .map(|m| async move {
            let failed = if is_same_host(&m.url, artifactory_base) {
                Err((
                    400,
                    "Adding members from same host is not allowed".to_string(),
                ))
            } else {
                check_remote(&m.url).await
            };
            failed
                .err()
                .map(|(code, reason)| failure_line(key, &m.url, code, &reason))
        });
    let lines: Vec<String> = futures::future::join_all(checks)
        .await
        .into_iter()
        .flatten()
        .collect();
    if lines.is_empty() {
        Ok(())
    } else {
        Err(refusal(key, &lines, create))
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod attribute_tests {
    //! The attribute-mode rules (formerly `repos::af_federated`'s tests).
    use super::*;
    use crate::compat::repos::model::PackageType;

    const BASE: &str = "http://127.0.0.1:8480/artifactory";

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn only_a_restated_enabled_member_list_keeps_the_federation() {
        let keeps = |body: Value| {
            let body = obj(body);
            let members = body
                .get(MEMBERS_FIELD)
                .map(|m| parse_members(m).unwrap())
                .unwrap_or_default();
            keeps_federation(&body, &members)
        };
        let me = format!("{BASE}/k");
        // The Terraform provider's update (REQ-TF-104).
        assert!(keeps(
            json!({"description": "v2", "members": [{"url": me, "enabled": true}]})
        ));
        // REQ-AF-REPOS-046: description only, disabled self, unknown mode.
        assert!(!keeps(json!({"description": "v2"})));
        assert!(!keeps(json!({"members": [{"url": me, "enabled": false}]})));
        assert!(!keeps(
            json!({"members": [{"url": me, "enabled": true, "mode": "bogusmode"}]})
        ));
        assert!(!keeps(json!({"members": []})));
    }

    fn own() -> Vec<String> {
        vec![BASE.to_string()]
    }

    fn view(config: Map<String, Value>) -> RepoView {
        RepoView {
            key: "f".into(),
            rclass: RClass::Local,
            package_type: PackageType::parse("generic").unwrap(),
            description: None,
            url: None,
            username: None,
            has_password: false,
            members: vec![],
            config,
        }
    }

    /// The config a federated create without body members stores.
    fn created(config: &mut Map<String, Value>, body: &Map<String, Value>) {
        check_create(config, body, "f", &own()).unwrap();
        let members = with_self(vec![], "http://h/artifactory", "f");
        config.insert(MEMBERS_FIELD.into(), to_value(&members));
    }

    #[test]
    fn rclass_names() {
        assert!(is_rclass("federated"));
        assert!(is_rclass("FEDERATED"));
        assert!(!is_rclass("local"));
        assert_eq!(storage_class(), RClass::Local);
    }

    #[test]
    fn create_stores_the_self_member_and_drops_disable_proxy() {
        let mut config = obj(json!({"disableProxy": true, "notes": "n"}));
        let body = obj(json!({"rclass": "federated"}));
        check_create(&mut config, &body, "f", &own()).unwrap();
        let members = with_self(vec![], &format!("{BASE}/"), "f");
        config.insert(MEMBERS_FIELD.into(), to_value(&members));
        assert_eq!(
            config.get(MEMBERS_FIELD),
            Some(&json!([{"url": "http://127.0.0.1:8480/artifactory/f", "enabled": true}]))
        );
        assert!(!config.contains_key("disableProxy"));
        assert_eq!(config.get("notes"), Some(&json!("n")));
        assert!(is_federated_config(&config));
    }

    #[test]
    fn a_second_member_on_this_host_is_refused() {
        let body = obj(json!({"members": [
            {"url": "http://127.0.0.1:8480/artifactory/f", "enabled": true},
            {"url": "http://127.0.0.1:8480/artifactory/other", "enabled": true},
        ]}));
        let err = check_create(&mut Map::new(), &body, "f", &own());
        assert_eq!(err.unwrap_err(), SAME_HOST);
        // The self member alone is fine.
        let body = obj(json!({"members": [{"url": "http://127.0.0.1:8480/artifactory/f"}]}));
        assert!(check_create(&mut Map::new(), &body, "f", &own()).is_ok());
    }

    #[test]
    fn rendering_and_update() {
        let mut config = Map::new();
        created(&mut config, &Map::new());
        let v = view(config.clone());
        assert!(v.is_federated());
        assert_eq!(v.rclass_name(), "federated");
        assert_eq!(v.list_type_name(), "FEDERATED");
        let doc = v.render();
        assert_eq!(doc["rclass"], json!("federated"));
        assert_eq!(doc["members"][0]["url"], json!("http://h/artifactory/f"));
        assert_eq!(doc["disableProxy"], json!(false));
        assert_eq!(
            v.list_entry("http://h/artifactory")["type"],
            json!("FEDERATED")
        );
        assert!(update_rclass_ok(&v, "federated"));
        assert!(update_rclass_ok(&v, "local"));
        assert!(!update_rclass_ok(&v, "remote"));

        // REQ-AF-REPOS-046: any accepted update, also one naming members
        // (a disabled self member), leaves a plain local repository.
        let mut body =
            obj(json!({"members": [{"url": "http://h/artifactory/f", "enabled": false}]}));
        let named = normalize_update(&mut body, &config).unwrap();
        assert_eq!(named.map(|m| m.len()), Some(1));
        drop_members(&mut config);
        let plain = view(config);
        assert!(!plain.is_federated());
        assert_eq!(plain.render()["rclass"], json!("local"));
        assert!(plain.render().get("members").is_none());
        assert_eq!(plain.list_type_name(), "LOCAL");
        assert!(!update_rclass_ok(&plain, "federated"));
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    const BASE: &str = "http://h:8480/artifactory";

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn members_parse_with_string_or_boolean_enabled() {
        let m = parse_members(&json!([
            {"url": "https://a/artifactory/x", "enabled": "true"},
            {"url": "https://b/artifactory/x", "enabled": false},
            {"url": " https://c/artifactory/x "},
        ]))
        .unwrap();
        assert_eq!(
            m.iter().map(|m| m.enabled).collect::<Vec<_>>(),
            [true, false, true]
        );
        assert_eq!(m[2].url, "https://c/artifactory/x");
        assert!(parse_members(&json!({})).is_err());
        assert!(parse_members(&json!([{"enabled": true}])).is_err());
        assert!(parse_members(&json!([{"url": "u", "enabled": 3}])).is_err());
    }

    #[test]
    fn federated_creates_become_local() {
        let mut b = obj(json!({"rclass": "federated"}));
        assert_eq!(normalize_create(&mut b).unwrap(), Some(vec![]));
        assert_eq!(b["rclass"], "local");

        let mut b = obj(json!({"rclass": "local", "members": [{"url": "u"}]}));
        assert_eq!(normalize_create(&mut b).unwrap().unwrap().len(), 1);
        assert_eq!(b["rclass"], "local");

        for body in [
            json!({"rclass": "local"}),
            json!({"rclass": "remote", "members": []}),
            json!({}),
        ] {
            let mut b = obj(body.clone());
            assert_eq!(normalize_create(&mut b).unwrap(), None);
            assert_eq!(Value::Object(b), body);
        }
        let mut b = obj(json!({"rclass": "federated", "members": "x"}));
        assert!(normalize_create(&mut b).is_err());
    }

    #[test]
    fn updates_accept_federated_only_for_a_federated_repository() {
        let fed = obj(json!({"members": []}));
        let mut b = obj(json!({"rclass": "federated", "members": [{"url": "u"}]}));
        assert_eq!(normalize_update(&mut b, &fed).unwrap().unwrap().len(), 1);
        assert_eq!(b["rclass"], "local");
        let mut b = obj(json!({"description": "d"}));
        assert_eq!(normalize_update(&mut b, &fed).unwrap(), None);

        let mut b = obj(json!({"rclass": "federated", "members": []}));
        assert_eq!(normalize_update(&mut b, &Map::new()).unwrap(), None);
        assert_eq!(b["rclass"], "federated", "a plain local keeps the refusal");
    }

    #[test]
    fn the_own_member_is_always_present_once() {
        let own = Member {
            url: format!("{BASE}/k/"),
            enabled: false,
        };
        let other = Member {
            url: "https://x/artifactory/k".into(),
            enabled: true,
        };
        let m = with_self(vec![other.clone()], BASE, "k");
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].url, format!("{BASE}/k"));
        assert!(m[0].enabled);
        let m = with_self(vec![own.clone(), other.clone(), other.clone()], BASE, "k");
        assert_eq!(m, vec![own, other]);
        assert!(is_self("HTTP://H:8480/artifactory/K/", BASE, "k"));
        assert!(!is_self("http://h:8480/artifactory/k2", BASE, "k"));
        assert!(is_same_host("http://h:8480/artifactory/k2", BASE));
        assert!(!is_same_host("http://other/artifactory/k2", BASE));
        assert_eq!(
            to_value(&with_self(vec![], BASE, "k")),
            json!([{"url": format!("{BASE}/k"), "enabled": true}])
        );
    }

    #[test]
    fn refusals_name_every_failed_member() {
        let lines = vec![failure_line("k", "https://x/artifactory/k", 0, "nope")];
        let e = refusal("k", &lines, true);
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.messages[0].starts_with(
            "Failed to create repository 'k'. Details: Failed to add the following federated \
             repositories to the federation:\nrepo: k, member: "
        ));
        let e = refusal("k", &lines, false);
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.messages[0].starts_with(
            "Failed to add the following federated repositories to the federation:\n"
        ));
        assert_eq!(
            lines[0],
            "repo: k, member: https://x/artifactory/k, status code: 0, message: nope"
        );
    }

    #[test]
    fn ping_url_drops_the_repository_key() {
        assert_eq!(
            ping_url("https://jpd/artifactory/k/").as_deref(),
            Some("https://jpd/artifactory/api/system/ping")
        );
        // Review M7: a path-less member keeps its host; query and fragment
        // never carry the ping path.
        for (m, want) in [
            ("https://jpd", "https://jpd/api/system/ping"),
            ("https://jpd/", "https://jpd/api/system/ping"),
            ("https://jpd/k?x=1#f", "https://jpd/api/system/ping"),
            (
                "https://jpd:8443/artifactory/k?a=b",
                "https://jpd:8443/artifactory/api/system/ping",
            ),
        ] {
            assert_eq!(ping_url(m).as_deref(), Some(want), "{m}");
        }
        assert_eq!(ping_url("not a url"), None);
        assert!(has_userinfo("https://u:p@jpd/artifactory/k"));
        assert!(has_userinfo("https://u@jpd/"));
        assert!(!has_userinfo("https://jpd/artifactory/k"));
        assert!(parse_members(&serde_json::json!([{"url": "https://u:p@jpd/k"}])).is_err());
        assert_eq!(ping_url("mailto:x@y"), None);
    }

    #[tokio::test]
    async fn own_members_pass_and_unresolvable_or_blocked_ones_fail() {
        let own = with_self(vec![], BASE, "k");
        assert!(validate(&own, BASE, "k", true).await.is_ok());
        for url in [
            "https://ep-nonexistent-jpd.invalid/artifactory/x",
            "http://169.254.169.254/artifactory/x",
            "http://h:8480/artifactory/other",
        ] {
            let m = with_self(
                vec![Member {
                    url: url.into(),
                    enabled: true,
                }],
                BASE,
                "k",
            );
            let e = validate(&m, BASE, "k", false).await.unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{url}");
        }
    }
}
