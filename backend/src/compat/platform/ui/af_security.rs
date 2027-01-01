//! Artifactory web-UI identity, security-config and system views (plan task
//! 12.3; REQ-ACCESS-073..076, 103 and 108): the signed-in user, users,
//! groups, permission targets, the lock policy and locked users, the token
//! list, the base URL, the licence catalogue, the system logs and the Sumo
//! Logic view.
//!
//! Built from the native tables and settings: users and groups through the
//! Access UI's queries, permission targets from
//! `compat_permission_targets`, the lockout from the instance config,
//! anonymous access from the guest-access policy, tokens from
//! [`listed_tokens`] (metadata only, never a value).

use std::collections::{BTreeSet, HashMap};

use axum::{
    extract::{OriginalUri, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::access::token_config;
use crate::compat::access_tokens::{listed_tokens, MAX_TTL_SECS};
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::handlers::artifactory_base;
use crate::error::AppError;

use super::access_views::{ui_groups, ui_users, UiUser};
use super::af::{af_route, flat, NOT_SERVED};
use super::views::ACCESS_UI;

type ViewResult<T> = Result<T, Response>;

fn db(e: impl ToString) -> Response {
    ArtifactoryError::from(AppError::Database(e.to_string())).into_response()
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    let views: [(&str, axum::routing::MethodRouter<SharedState>); 20] = [
        ("/auth/current", get(auth_current)),
        ("/users", get(users)),
        ("/users/groups", get(groups)),
        ("/users/{name}", get(user_one)),
        ("/permissiontargets/allUsersGroups", get(all_users_groups)),
        ("/permissiontargets/{name}", get(target)),
        ("/permissiontargets/{name}/{part}", get(target_part)),
        ("/securityconfig", get(security_config)),
        ("/securityconfig/userLockPolicy", get(lock_policy)),
        ("/securityconfig/lockedUsers", get(locked_users)),
        ("/admin/security/accesstokens/tokens", get(tokens)),
        ("/basicConfig", get(basic_config)),
        ("/licenses/crud", get(licenses)),
        ("/licenses/crud/{name}", get(license_one)),
        ("/licenseexport", get(license_export)),
        ("/systemlogs/initialize", get(logs_initialize)),
        ("/systemlogs/logData", get(log_data)),
        ("/systemlogs/downloadFile", get(log_download)),
        ("/sumologic", get(sumo).put(refuse_write)),
        (
            "/sumologic/auth_callback/{setup}/{user}",
            get(sumo_callback),
        ),
    ];
    let router = views
        .into_iter()
        .fold(Router::new(), |r, (p, m)| af_route(r, p, m));
    let router = [
        "/sumologic/refreshToken",
        "/sumologic/registerSumoLogicApplication",
        "/sumologic/reset",
        "/sumologic/updateProxy",
    ]
    .into_iter()
    .fold(router, |r, p| af_route(r, p, post(refuse_write)));
    let router = super::ui_route(
        router,
        &format!("{ACCESS_UI}/security/config"),
        get(access_security_config),
    );
    super::ui_route(
        router,
        &format!("{ACCESS_UI}/security/config/tokenValues"),
        get(token_values),
    )
}

// --- ACCESS-073/074: users, groups, permission targets ----------------------

/// The UI user document (`policyViewer`/`policyManager` follow admin).
pub fn ui_user_doc(name: &str, email: Option<&str>, admin: bool, realm: &str) -> Value {
    json!({
        "name": name,
        "email": email,
        "admin": admin,
        "policyViewer": admin,
        "policyManager": admin,
        "realm": realm,
        "profileUpdatable": realm == "internal",
    })
}

fn listed_user(u: &UiUser) -> Value {
    let mut d = ui_user_doc(
        &u.username,
        None,
        u.admin,
        &crate::compat::security::users::realm_of(&u.auth_provider),
    );
    d["groups"] = json!(u.groups);
    d["disableLoginAccess"] = json!(!u.is_active);
    d
}

async fn auth_current(CompatUser(u): CompatUser) -> Json<Value> {
    Json(ui_user_doc(
        &u.username,
        Some(&u.email),
        u.is_admin,
        "internal",
    ))
}

async fn users(State(state): State<SharedState>, _a: CompatAdmin) -> ViewResult<Json<Vec<Value>>> {
    let rows = ui_users(&state, None)
        .await
        .map_err(IntoResponse::into_response)?;
    Ok(Json(rows.iter().map(listed_user).collect()))
}

async fn user_one(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    Path(name): Path<String>,
) -> ViewResult<Json<Value>> {
    let rows = ui_users(&state, Some(&name))
        .await
        .map_err(IntoResponse::into_response)?;
    rows.first()
        .map(|u| Json(listed_user(u)))
        .ok_or_else(|| flat(StatusCode::NOT_FOUND, &format!("No such user '{name}'.")))
}

async fn groups(State(state): State<SharedState>, _a: CompatAdmin) -> ViewResult<Json<Vec<Value>>> {
    let rows = ui_groups(&state, None)
        .await
        .map_err(IntoResponse::into_response)?;
    Ok(Json(
        rows.iter()
            .map(|g| {
                json!({
                    "name": g.name,
                    "description": g.description,
                    "autoJoin": g.auto_join.unwrap_or(false),
                    "adminPrivileges": g.admin_privileges.unwrap_or(false),
                    "external": g.external_source.is_some(),
                })
            })
            .collect(),
    ))
}

async fn all_users_groups(
    State(state): State<SharedState>,
    _a: CompatAdmin,
) -> ViewResult<Json<Value>> {
    let users = ui_users(&state, None)
        .await
        .map_err(IntoResponse::into_response)?;
    let groups = ui_groups(&state, None)
        .await
        .map_err(IntoResponse::into_response)?;
    Ok(Json(json!({
        "allUsers": users.iter().map(|u| json!({ "principal": u.username, "admin": u.admin })).collect::<Vec<_>>(),
        "allGroups": groups.iter().map(|g| json!({ "principal": g.name })).collect::<Vec<_>>(),
    })))
}

async fn target_doc(state: &SharedState, name: &str) -> ViewResult<Value> {
    let doc: Option<Value> = arsenal_store::query_scalar(
        "SELECT document FROM compat_permission_targets WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(db)?;
    doc.ok_or_else(|| {
        flat(
            StatusCode::NOT_FOUND,
            &format!("Permission target '{name}' not found!"),
        )
    })
}

/// The principals of `kind` (`users`/`groups`) a target names in any
/// section, or its sections' resources.
pub fn target_view(doc: &Value, part: &str) -> Option<Value> {
    let sections = doc.as_object()?.iter().filter(|(k, _)| *k != "name");
    match part {
        "users" | "groups" => {
            let names: BTreeSet<String> = sections
                .filter_map(|(_, s)| s.pointer(&format!("/actions/{part}"))?.as_object())
                .flat_map(|m| m.keys().cloned())
                .collect();
            Some(json!(names))
        }
        "resources" => Some(Value::Object(
            sections
                .map(|(k, s)| {
                    let mut s = s.clone();
                    if let Some(o) = s.as_object_mut() {
                        o.remove("actions");
                    }
                    (k.clone(), s)
                })
                .collect(),
        )),
        _ => None,
    }
}

async fn target(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    Path(name): Path<String>,
) -> ViewResult<Json<Value>> {
    Ok(Json(target_doc(&state, &name).await?))
}

async fn target_part(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    Path((name, part)): Path<(String, String)>,
) -> ViewResult<Json<Value>> {
    let doc = target_doc(&state, &name).await?;
    target_view(&doc, &part)
        .map(Json)
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())
}

// --- ACCESS-074/103: security configuration ---------------------------------

/// The Artifactory UI security configuration.
pub fn security_config_doc(anonymous: bool) -> Value {
    json!({
        "anonAccessEnabled": anonymous,
        "anonAccessToBuildInfosDisabled": false,
        "buildGlobalBasicReadAllowed": false,
        "buildGlobalBasicReadForAnonymous": false,
        "hideUnauthorizedResources": false,
        "passwordSettings": { "encryptionPolicy": "SUPPORTED" },
    })
}

async fn security_config(State(state): State<SharedState>, _a: CompatAdmin) -> Json<Value> {
    Json(security_config_doc(
        state.guest_access_policy.is_enabled().await,
    ))
}

/// The lock policy: enabled when the lockout threshold is positive.
pub fn lock_policy_doc(threshold: u32) -> Value {
    json!({ "enabled": threshold > 0, "loginAttempts": threshold })
}

async fn lock_policy(State(state): State<SharedState>, _a: CompatAdmin) -> Json<Value> {
    Json(lock_policy_doc(state.config.account_lockout_threshold))
}

async fn locked_users(
    State(state): State<SharedState>,
    _a: CompatAdmin,
) -> ViewResult<Json<Vec<String>>> {
    let names: Vec<String> = arsenal_store::query_scalar(
        "SELECT username FROM users WHERE locked_until > now() ORDER BY username",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    Ok(Json(names))
}

/// The Access UI security configuration.
pub fn access_security_doc(anonymous: bool) -> Value {
    json!({
        "multi_factor_authentication": { "enabled": false },
        "authentication": { "password_expiration": { "enabled": false } },
        "anonymous_access_enabled": anonymous,
        "allow_anonymous_in_projects": false,
        "hide_unauthorized_resources": false,
    })
}

async fn access_security_config(State(state): State<SharedState>, _a: CompatAdmin) -> Json<Value> {
    Json(access_security_doc(
        state.guest_access_policy.is_enabled().await,
    ))
}

async fn token_values(State(state): State<SharedState>, _a: CompatAdmin) -> Json<Value> {
    Json(json!({
        "default_token_expiry": token_config::default_expiry(&state.db).await,
        "max_token_expiry": MAX_TTL_SECS,
    }))
}

// --- ACCESS-076: tokens; ACCESS-075: base URL and licences ------------------

/// A token in the UI's camel case.
pub fn ui_token(t: &Value) -> Value {
    json!({
        "tokenId": t["token_id"],
        "issuer": t["issuer"],
        "subject": t["subject"],
        "expiry": t.get("expiry").cloned().unwrap_or(Value::Null),
        "issuedAt": t["issued_at"],
        "refreshable": t["refreshable"],
        "description": t.get("description").cloned().unwrap_or(Value::Null),
    })
}

async fn tokens(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
) -> ViewResult<Json<Vec<Value>>> {
    let list = listed_tokens(&state.db, &u).await.map_err(db)?;
    Ok(Json(list.iter().map(ui_token).collect()))
}

async fn basic_config(
    _a: CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Json<Value> {
    let af = artifactory_base(&headers, &uri);
    Json(json!({ "baseUrl": af.trim_end_matches("/artifactory") }))
}

/// The licence catalogue: `(name, longName, url)`.
pub const LICENSES: [(&str, &str, &str); 8] = [
    (
        "Apache-2.0",
        "The Apache Software License, Version 2.0",
        "https://www.apache.org/licenses/LICENSE-2.0",
    ),
    (
        "MIT",
        "The MIT License",
        "https://opensource.org/licenses/MIT",
    ),
    (
        "BSD-2-Clause",
        "BSD 2-Clause \"Simplified\" License",
        "https://opensource.org/licenses/BSD-2-Clause",
    ),
    (
        "BSD-3-Clause",
        "BSD 3-Clause \"New\" or \"Revised\" License",
        "https://opensource.org/licenses/BSD-3-Clause",
    ),
    (
        "GPL-2.0",
        "GNU General Public License v2.0",
        "https://www.gnu.org/licenses/old-licenses/gpl-2.0.html",
    ),
    (
        "GPL-3.0",
        "GNU General Public License v3.0",
        "https://www.gnu.org/licenses/gpl-3.0.html",
    ),
    (
        "LGPL-2.1",
        "GNU Lesser General Public License v2.1",
        "https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html",
    ),
    (
        "MPL-2.0",
        "Mozilla Public License 2.0",
        "https://www.mozilla.org/MPL/2.0/",
    ),
];

/// One licence; an unknown name answers the empty template the UI fills.
pub fn license_doc(name: &str) -> Value {
    match LICENSES
        .iter()
        .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
    {
        Some((n, long, url)) => json!({
            "name": n, "longName": long, "url": url, "comments": "", "regexp": "", "approved": true,
        }),
        None => json!({
            "name": name, "longName": null, "url": null, "comments": null, "regexp": null, "approved": false,
        }),
    }
}

async fn licenses(_a: CompatAdmin) -> Json<Vec<Value>> {
    Json(LICENSES.iter().map(|(n, _, _)| license_doc(n)).collect())
}

async fn license_one(_a: CompatAdmin, Path(name): Path<String>) -> Json<Value> {
    Json(license_doc(&name))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The catalogue as the original's export XML.
pub fn license_xml() -> String {
    let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<licenses>\n");
    for (n, long, url) in LICENSES {
        x.push_str(&format!(
            "  <license>\n    <name>{}</name>\n    <longName>{}</longName>\n    <url>{}</url>\n    <approved>true</approved>\n  </license>\n",
            xml_escape(n),
            xml_escape(long),
            xml_escape(url)
        ));
    }
    x.push_str("</licenses>\n");
    x
}

async fn license_export(_a: CompatAdmin) -> Response {
    ([(header::CONTENT_TYPE, "application/xml")], license_xml()).into_response()
}

// --- ACCESS-108: system logs and Sumo Logic ---------------------------------

/// The log names the viewer offers: the original's four, the same list the
/// live-log routes use (REQ-INTEGRATIONS-020). The fork logs to its process
/// output, so each one reads empty.
pub const LOGS: [&str; 4] = crate::compat::ui::system_logs::LOG_NAMES;

fn log_missing(id: &str) -> String {
    format!("Log named {id} not found!")
}

fn log_id(q: &HashMap<String, String>) -> ViewResult<String> {
    let id = q.get("id").cloned().unwrap_or_default();
    if LOGS.contains(&id.as_str()) {
        Ok(id)
    } else {
        Err(flat(StatusCode::NOT_FOUND, &log_missing(&id)))
    }
}

async fn logs_initialize(_a: CompatAdmin) -> Json<Value> {
    Json(json!({ "logs": LOGS, "refreshRateSecs": 10, "logsDirectory": null }))
}

async fn log_data(
    _a: CompatAdmin,
    Query(q): Query<HashMap<String, String>>,
) -> ViewResult<Json<Value>> {
    log_id(&q)?;
    Ok(Json(json!({
        "logContent": "",
        "fileSize": 0,
        "lastUpdateModified": 0,
        "lastUpdateLabel": 0,
    })))
}

async fn log_download(_a: CompatAdmin, Query(q): Query<HashMap<String, String>>) -> Response {
    let id = q.get("id").cloned().unwrap_or_default();
    if !LOGS.contains(&id.as_str()) {
        let inner = json!({ "error": log_missing(&id) }).to_string();
        return ArtifactoryError::not_found(inner).into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{id}\""),
            ),
        ],
        "",
    )
        .into_response()
}

/// Sumo Logic's service URL, the `sumoBaseUrl` of an unconfigured instance.
pub const SUMO_BASE_URL: &str = "https://service.sumologic.com";
/// The license type an unconfigured instance reports.
pub const SUMO_LICENSE_TYPE: &str = "Enterprise";

/// The Sumo Logic view of the signed-in user (not configured): only keys of
/// the original's document, with its defaults (REQ-INTEGRATIONS-045).
pub fn sumo_doc(base: &str, user: &str, email: &str) -> Value {
    json!({
        "enabled": false,
        "email": email,
        "redirectUrl": format!("{base}/ui/sumologic/auth_callback/{user}"),
        "sumoBaseUrl": SUMO_BASE_URL,
        "licenseType": SUMO_LICENSE_TYPE,
    })
}

async fn sumo(
    CompatAdmin(u): CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Json<Value> {
    let af = artifactory_base(&headers, &uri);
    Json(sumo_doc(&af, &u.username, &u.email))
}

async fn sumo_callback(
    _a: CompatAdmin,
    Path((setup, _user)): Path<(String, String)>,
) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!(
        "Error handling authorization callback request from Sumo Logic: unexpected setup type: {setup}"
    ))
}

/// The Sumo Logic writes are registered; the integration is not served.
async fn refuse_write(_a: CompatAdmin) -> ArtifactoryError {
    ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, NOT_SERVED)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_doc_carries_the_policy_flags() {
        let d = ui_user_doc("a", None, true, "internal");
        for k in ["name", "admin", "policyViewer", "policyManager"] {
            assert!(d.get(k).is_some(), "{k}");
        }
        assert_eq!(
            ui_user_doc("b", None, false, "ldap")["policyManager"],
            false
        );
    }

    #[test]
    fn target_views_collect_principals_and_resources() {
        let doc = json!({
            "name": "t",
            "repo": { "repositories": ["r"], "actions": { "users": { "u1": ["READ"] }, "groups": { "g1": ["READ"] } } },
            "build": { "repositories": ["artifactory-build-info"], "actions": { "users": { "u2": ["READ"] } } },
        });
        assert_eq!(target_view(&doc, "users").unwrap(), json!(["u1", "u2"]));
        assert_eq!(target_view(&doc, "groups").unwrap(), json!(["g1"]));
        let res = target_view(&doc, "resources").unwrap();
        assert_eq!(res["repo"], json!({ "repositories": ["r"] }));
        assert!(target_view(&doc, "other").is_none());
    }

    #[test]
    fn lock_policy_follows_the_threshold() {
        assert_eq!(
            lock_policy_doc(5),
            json!({ "enabled": true, "loginAttempts": 5 })
        );
        assert_eq!(lock_policy_doc(0)["enabled"], false);
    }

    #[test]
    fn security_docs_report_anonymous_access() {
        assert_eq!(security_config_doc(true)["anonAccessEnabled"], true);
        let d = access_security_doc(false);
        assert_eq!(d["anonymous_access_enabled"], false);
        assert!(d.get("multi_factor_authentication").is_some());
    }

    #[test]
    fn tokens_are_camel_cased_without_a_value() {
        let t = json!({ "token_id": "i", "issuer": "x", "subject": "s", "issued_at": 1, "refreshable": false });
        let u = ui_token(&t);
        assert_eq!(
            (u["tokenId"].clone(), u["subject"].clone()),
            (json!("i"), json!("s"))
        );
        assert!(u.get("access_token").is_none());
    }

    #[test]
    fn licenses_cover_apache_and_unknown_names() {
        assert_eq!(license_doc("apache-2.0")["name"], "Apache-2.0");
        let u = license_doc("zz");
        for k in ["name", "longName", "url", "comments"] {
            assert!(u.get(k).is_some(), "{k}");
        }
        let x = license_xml();
        assert!(x.contains("<licenses>") && x.contains("<name>Apache-2.0</name>"));
        assert!(x.contains("&quot;Simplified&quot;"));
    }

    #[test]
    fn log_ids_are_checked_against_the_catalogue() {
        let q = |id: &str| HashMap::from([("id".to_string(), id.to_string())]);
        assert_eq!(
            log_id(&q("artifactory-service.log")).unwrap(),
            "artifactory-service.log"
        );
        let r = log_id(&q("../etc/passwd")).unwrap_err();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert!(log_id(&HashMap::new()).is_err());
    }

    #[test]
    fn sumo_redirect_names_the_user() {
        let d = sumo_doc("http://h/artifactory", "admin", "a@x");
        assert_eq!(
            d["redirectUrl"],
            "http://h/artifactory/ui/sumologic/auth_callback/admin"
        );
        assert_eq!(d["enabled"], false);
        assert_eq!(d["sumoBaseUrl"], SUMO_BASE_URL);
        assert_eq!(d["licenseType"], SUMO_LICENSE_TYPE);
        assert!(d.get("clientId").is_none());
    }

    #[test]
    fn security_routes_build() {
        let _ = routes();
    }
}
