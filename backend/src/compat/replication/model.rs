//! Wire shapes and pure rules of the replication configuration API
//! (PLAN-core 2.6.2; REQ-AF-REPOS-018 020 021 036 042).

use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

/// Default `socketTimeoutMillis` of a new target.
pub const DEFAULT_SOCKET_TIMEOUT_MILLIS: i32 = 15_000;
/// `status` of a replication that never ran.
pub const NEVER_RUN: &str = "never_run";
/// The refusal of `checkBinaryExistenceInFilestore=true` (REQ-AF-REPOS-042).
pub const CHECK_BINARY_REFUSAL: &str =
    "isCheckBinaryExistenceInFilestore requires enterprise plus license";
/// Message of the receiver routes called without the delegate header (036).
pub const DELEGATE_HEADER: &str = "X-Auth-Token-Delegate";

/// One replication target as a client sends it. Every field is optional so
/// a `POST` can update only what it names.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TargetBody {
    pub url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub enabled: Option<bool>,
    pub cron_exp: Option<String>,
    pub sync_deletes: Option<bool>,
    pub sync_properties: Option<bool>,
    pub sync_statistics: Option<bool>,
    pub socket_timeout_millis: Option<i32>,
    pub replication_key: Option<String>,
    pub enable_event_replication: Option<bool>,
    pub path_prefix: Option<String>,
    pub include_path_prefix_pattern: Option<String>,
    pub exclude_path_prefix_pattern: Option<String>,
    pub disable_proxy: Option<bool>,
    pub check_binary_existence_in_filestore: Option<bool>,
}

/// The body of `api/replications/multiple/<key>`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultipleBody {
    pub cron_exp: Option<String>,
    pub enable_event_replication: Option<bool>,
    #[serde(default)]
    pub replications: Vec<TargetBody>,
}

/// The body of `api/replications/{enable,disable}`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct IncludeBody {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// A stored target (`compat_af_replications` row).
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct Target {
    pub id: Uuid,
    pub repository_id: Uuid,
    pub url: Option<String>,
    pub username: Option<String>,
    pub password_enc: Option<Vec<u8>>,
    pub enabled: bool,
    pub cron_exp: Option<String>,
    pub sync_deletes: bool,
    pub sync_properties: bool,
    pub sync_statistics: bool,
    pub socket_timeout_millis: i32,
    pub replication_key: String,
    pub enable_event_replication: bool,
    pub path_prefix: Option<String>,
    pub include_path_prefix_pattern: Option<String>,
    pub exclude_path_prefix_pattern: Option<String>,
    pub disable_proxy: bool,
    pub check_binary_existence: bool,
    pub last_status: String,
    pub last_completed: Option<DateTime<Utc>>,
    pub target_status: Value,
}

impl Target {
    /// A new target of `repository_id` with the original's defaults.
    pub fn new(repository_id: Uuid) -> Self {
        Self {
            id: Uuid::new_v4(),
            repository_id,
            url: None,
            username: None,
            password_enc: None,
            enabled: true,
            cron_exp: None,
            sync_deletes: false,
            sync_properties: true,
            sync_statistics: false,
            socket_timeout_millis: DEFAULT_SOCKET_TIMEOUT_MILLIS,
            replication_key: new_replication_key(),
            enable_event_replication: false,
            path_prefix: None,
            include_path_prefix_pattern: None,
            exclude_path_prefix_pattern: None,
            disable_proxy: false,
            check_binary_existence: false,
            last_status: NEVER_RUN.to_string(),
            last_completed: None,
            target_status: json!({}),
        }
    }

    /// Apply the fields `body` names; `encrypt` turns a clear-text password
    /// into its stored form. `url` is applied by the caller (it decides
    /// push or pull).
    pub fn apply(&mut self, body: &TargetBody, encrypt: impl Fn(&str) -> Vec<u8>) {
        fn set<T: Clone>(dst: &mut T, src: &Option<T>) {
            if let Some(v) = src {
                *dst = v.clone();
            }
        }
        fn set_opt(dst: &mut Option<String>, src: &Option<String>) {
            if let Some(v) = src {
                *dst = (!v.is_empty()).then(|| v.clone());
            }
        }
        set_opt(&mut self.username, &body.username);
        if let Some(p) = &body.password {
            self.password_enc = (!p.is_empty()).then(|| encrypt(p));
        }
        set(&mut self.enabled, &body.enabled);
        set_opt(&mut self.cron_exp, &body.cron_exp);
        set(&mut self.sync_deletes, &body.sync_deletes);
        set(&mut self.sync_properties, &body.sync_properties);
        set(&mut self.sync_statistics, &body.sync_statistics);
        set(&mut self.socket_timeout_millis, &body.socket_timeout_millis);
        if let Some(k) = body.replication_key.as_deref().filter(|k| !k.is_empty()) {
            self.replication_key = k.to_string();
        }
        set(
            &mut self.enable_event_replication,
            &body.enable_event_replication,
        );
        set_opt(&mut self.path_prefix, &body.path_prefix);
        set_opt(
            &mut self.include_path_prefix_pattern,
            &body.include_path_prefix_pattern,
        );
        set_opt(
            &mut self.exclude_path_prefix_pattern,
            &body.exclude_path_prefix_pattern,
        );
        set(&mut self.disable_proxy, &body.disable_proxy);
        set(
            &mut self.check_binary_existence,
            &body.check_binary_existence_in_filestore,
        );
    }

    /// The include prefix the replication filters on: `pathPrefix` is the
    /// legacy name of `includePathPrefixPattern`.
    pub fn include_prefix(&self) -> Option<&str> {
        self.include_path_prefix_pattern
            .as_deref()
            .or(self.path_prefix.as_deref())
    }

    /// `PUSH` for a target URL, `PULL` for a remote's own upstream.
    pub fn replication_type(&self) -> &'static str {
        if self.url.is_some() {
            "PUSH"
        } else {
            "PULL"
        }
    }
}

/// A fresh replication key.
pub fn new_replication_key() -> String {
    Uuid::new_v4().simple().to_string()
}

/// One target in `GET api/replications/<key>`.
pub fn render_target(repo_key: &str, t: &Target) -> Value {
    json!({
        "repoKey": repo_key,
        "url": t.url.clone().unwrap_or_default(),
        "username": t.username.clone().unwrap_or_default(),
        // The stored password is never returned, not even as ciphertext.
        "password": Value::Null,
        "enabled": t.enabled,
        "cronExp": t.cron_exp,
        "syncDeletes": t.sync_deletes,
        "syncProperties": t.sync_properties,
        "syncStatistics": t.sync_statistics,
        "socketTimeoutMillis": t.socket_timeout_millis,
        "replicationKey": t.replication_key,
        "enableEventReplication": t.enable_event_replication,
        "pathPrefix": t.include_prefix().unwrap_or_default(),
        "includePathPrefixPattern": t.include_prefix().unwrap_or_default(),
        "excludePathPrefixPattern": t.exclude_path_prefix_pattern.clone().unwrap_or_default(),
        "disableProxy": t.disable_proxy,
        "checkBinaryExistenceInFilestore": t.check_binary_existence,
    })
}

/// One entry of the global `GET api/replications` (no credentials).
/// `upstream` is the remote's declared URL for a pull replication.
pub fn render_global(repo_key: &str, t: &Target, upstream: Option<&str>) -> Value {
    json!({
        "repoKey": repo_key,
        "replicationType": t.replication_type(),
        "enabled": t.enabled,
        "cronExp": t.cron_exp,
        "syncDeletes": t.sync_deletes,
        "syncProperties": t.sync_properties,
        "syncStatistics": t.sync_statistics,
        "pathPrefix": t.include_prefix().unwrap_or_default(),
        "includePathPrefixPattern": t.include_prefix().unwrap_or_default(),
        "excludePathPrefixPattern": t.exclude_path_prefix_pattern.clone().unwrap_or_default(),
        "enableEventReplication": t.enable_event_replication,
        "checkBinaryExistenceInFilestore": t.check_binary_existence,
        "url": t.url.as_deref().or(upstream).unwrap_or_default(),
    })
}

fn time(t: Option<&DateTime<Utc>>) -> Value {
    t.map(|t| json!(t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)))
        .unwrap_or(Value::Null)
}

/// `GET api/replication/<key>`: the overall status is that of the most
/// recent run; push replications list each target.
pub fn render_status(targets: &[Target]) -> Value {
    let latest = targets
        .iter()
        .filter(|t| t.last_completed.is_some())
        .max_by_key(|t| t.last_completed);
    let status = latest
        .map(|t| t.last_status.clone())
        .unwrap_or_else(|| NEVER_RUN.to_string());
    let pushes: Vec<Value> = targets
        .iter()
        .filter(|t| t.url.is_some())
        .map(|t| {
            json!({
                "url": t.url,
                "repoKey": t.target_status.get("repoKey").cloned().unwrap_or(Value::Null),
                "status": t.last_status,
                "lastCompleted": time(t.last_completed.as_ref()),
            })
        })
        .collect();
    json!({
        "status": status,
        "lastCompleted": time(latest.and_then(|t| t.last_completed.as_ref())),
        "targets": pushes,
        "repositories": {},
    })
}

/// A Quartz cron expression (seconds first, `?` allowed).
pub fn validate_cron(expr: &str) -> Result<(), String> {
    cron::Schedule::from_str(expr.trim())
        .map(|_| ())
        .map_err(|_| format!("Invalid cron expression: '{expr}'"))
}

/// Body-level checks shared by every write: cron syntax and the licence
/// refusal of `checkBinaryExistenceInFilestore`.
pub fn validate_target(t: &Target) -> Result<(), (u16, String)> {
    match t.cron_exp.as_deref() {
        None => return Err((400, "cronExp is required".into())),
        Some(c) => validate_cron(c).map_err(|m| (400, m))?,
    }
    if t.check_binary_existence {
        return Err((403, CHECK_BINARY_REFUSAL.into()));
    }
    if t.socket_timeout_millis < 0 {
        return Err((400, "socketTimeoutMillis must not be negative".into()));
    }
    Ok(())
}

/// A channel string of an event pull replication: the remote's URL.
pub fn channel(base: &str, remote_key: &str) -> String {
    format!("{}/{remote_key}", base.trim_end_matches('/'))
}

/// Whether `url` is one of `include` (trailing `/` ignored).
pub fn url_matches(url: &str, include: &[String]) -> bool {
    let u = url.trim_end_matches('/');
    include.iter().any(|i| i.trim_end_matches('/') == u)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn enc(p: &str) -> Vec<u8> {
        p.bytes().rev().collect()
    }

    #[test]
    fn new_target_has_the_original_defaults() {
        let t = Target::new(Uuid::nil());
        assert!(t.enabled && t.sync_properties);
        assert!(!t.sync_deletes && !t.enable_event_replication && !t.check_binary_existence);
        assert_eq!(t.socket_timeout_millis, 15000);
        assert_eq!(t.last_status, NEVER_RUN);
        assert!(!t.replication_key.is_empty());
        assert_ne!(t.replication_key, Target::new(Uuid::nil()).replication_key);
    }

    #[test]
    fn apply_sets_only_named_fields_and_never_keeps_clear_text() {
        let mut t = Target::new(Uuid::nil());
        let body: TargetBody = serde_json::from_value(json!({
            "username": "u", "password": "secret", "enabled": false,
            "cronExp": "0 0 12 * * ?", "includePathPrefixPattern": "a/",
            "excludePathPrefixPattern": "b/", "disableProxy": true, "syncStatistics": true
        }))
        .unwrap();
        t.apply(&body, enc);
        assert_eq!(t.password_enc.as_deref(), Some(&b"terces"[..]));
        assert!(!t.enabled && t.disable_proxy && t.sync_statistics && t.sync_properties);
        let key = t.replication_key.clone();
        t.apply(
            &TargetBody {
                enabled: Some(true),
                ..Default::default()
            },
            enc,
        );
        assert!(t.enabled);
        assert_eq!(t.username.as_deref(), Some("u"));
        assert_eq!(t.password_enc.as_deref(), Some(&b"terces"[..]));
        assert_eq!(t.replication_key, key);
        let v = render_target("src", &t);
        assert_ne!(v["password"], json!("secret"));
        assert_eq!(v["pathPrefix"], json!("a/"));
        assert_eq!(v["excludePathPrefixPattern"], json!("b/"));
        assert_eq!(v["checkBinaryExistenceInFilestore"], json!(false));
    }

    #[test]
    fn global_entry_has_every_key_and_no_password() {
        let mut t = Target::new(Uuid::nil());
        t.url = Some("http://h/artifactory/t".into());
        t.password_enc = Some(vec![1, 2]);
        let v = render_global("src", &t, None);
        for k in [
            "repoKey",
            "replicationType",
            "enabled",
            "cronExp",
            "syncDeletes",
            "syncProperties",
            "pathPrefix",
            "includePathPrefixPattern",
            "excludePathPrefixPattern",
            "enableEventReplication",
            "checkBinaryExistenceInFilestore",
            "url",
            "syncStatistics",
        ] {
            assert!(v.get(k).is_some(), "{k}");
        }
        assert!(v.get("password").is_none());
        assert_eq!(v["replicationType"], json!("PUSH"));
        t.url = None;
        let v = render_global("rem", &t, Some("http://up/x"));
        assert_eq!(v["replicationType"], json!("PULL"));
        assert_eq!(v["url"], json!("http://up/x"));
    }

    #[test]
    fn status_is_never_run_until_a_run_completes() {
        let mut a = Target::new(Uuid::nil());
        a.url = Some("http://h/a".into());
        let v = render_status(std::slice::from_ref(&a));
        assert_eq!(v["status"], json!("never_run"));
        assert_eq!(v["lastCompleted"], Value::Null);
        assert_eq!(v["targets"].as_array().unwrap().len(), 1);
        a.last_status = "ok".into();
        a.last_completed = Some(Utc::now());
        let v = render_status(&[a]);
        assert_eq!(v["status"], json!("ok"));
        assert!(v["lastCompleted"].as_str().is_some());
        assert_eq!(render_status(&[])["status"], json!("never_run"));
    }

    #[test]
    fn validation_rejects_bad_cron_and_check_binary_existence() {
        let mut t = Target::new(Uuid::nil());
        assert_eq!(validate_target(&t).unwrap_err().0, 400);
        t.cron_exp = Some("0 0 12 * * ?".into());
        assert!(validate_target(&t).is_ok());
        t.cron_exp = Some("not a cron".into());
        assert_eq!(validate_target(&t).unwrap_err().0, 400);
        t.cron_exp = Some("0 0/5 * ? * MON-FRI".into());
        assert!(validate_target(&t).is_ok());
        t.check_binary_existence = true;
        let (s, m) = validate_target(&t).unwrap_err();
        assert_eq!(s, 403);
        assert!(m.contains("isCheckBinaryExistenceInFilestore requires enterprise plus"));
    }

    #[test]
    fn include_matching_ignores_trailing_slash() {
        let inc = vec!["http://h/artifactory/b/".to_string()];
        assert!(url_matches("http://h/artifactory/b", &inc));
        assert!(!url_matches("http://h/artifactory/a", &inc));
        assert_eq!(
            channel("http://h/artifactory/", "r"),
            "http://h/artifactory/r"
        );
    }
}
