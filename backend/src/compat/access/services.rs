//! Plan task 7.5 (REQ-ACCESS-065, 088, 089): the write-oriented Access
//! service routes (MFA, OAuth providers and tokens, integrations, proxies,
//! registry/join, events, import, agent pairing, v1 login).
//!
//! The fork has none of these features (no MFA authenticators, OAuth
//! providers, integrations, Access proxies, JPD registry or agent pairing),
//! so the reads answer the empty state the original shows on a fresh
//! instance and the unknown-id answers it gives:
//!
//! - `GET .../auth/mfa/config` → `{"authenticators":[]}`
//! - `GET .../integrations` → `[]`; `.../integrations/templates` → the
//!   built-in IDE templates ([`TEMPLATES`]); `.../integrations/<id>` →
//!   `404 Integration not found. clientId: <id>`; `.../integrations/<id>/test`
//!   → `400` (the id is never the caller's, no integration exists);
//!   `.../integrations/users/<u>/authorize` → `400` unless `<u>` is the
//!   caller, then `[]`.
//! - `GET .../oauth/providers` → `[]`; `.../general_settings` →
//!   `{"enabled":false}`; `.../oauth/providers/<n>` → `404`.
//! - `GET .../proxies`, `getNonAdminProxies`, `proxyKeys` → `[]`;
//!   `.../proxies/<key>` → `404`.
//!
//! Every write in [`WRITES`] is registered for its methods (so `OPTIONS`
//! answers `200` + `Allow`, task 0.6); an admin call is refused `400`
//! naming the unsupported route, nothing is stored. Anonymous callers get
//! `401`, non-admins `403`. Reads of the integrations, MFA, OAuth general
//! settings and non-admin proxies need an authenticated caller; the rest are
//! admin only.

use axum::{
    extract::Path,
    http::{Method, StatusCode, Uri},
    routing::{delete, get, head, post, put, MethodRouter},
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::AccessError;

const V1: &str = "/access/api/v1";

/// `(path below /access/api/v1, methods)` of every refused write route.
pub const WRITES: &[(&str, &[&str])] = &[
    // REQ-ACCESS-088: login, MFA, OAuth tokens and integrations.
    ("/auth/authenticate", &["POST"]),
    ("/auth/login", &["POST"]),
    ("/auth/mfa/config", &["POST"]),
    ("/auth/mfa/{kind}/enroll", &["POST"]),
    ("/auth/mfa/{kind}/verify", &["POST"]),
    ("/auth/verify", &["POST"]),
    ("/integrations", &["POST"]),
    ("/integrations/central", &["POST"]),
    ("/integrations/{id}/token", &["POST"]),
    (
        "/integrations/{id}/users/{user}/authorize",
        &["POST", "DELETE"],
    ),
    ("/oauth/providers/{name}", &["PUT", "DELETE"]),
    ("/oauth/providers/general_settings", &["PUT"]),
    ("/oauth/token/{id}", &["HEAD", "DELETE"]),
    ("/oauth/token/revoke", &["POST"]),
    ("/oauth/token/username/{user}", &["DELETE"]),
    ("/oauth/token/username/{user}/{id}", &["DELETE"]),
    // REQ-ACCESS-089: configuration, registry, import, events, proxies,
    // agent pairing (`DELETE /cert/trusted/<x>` lives in `certs.rs`, the
    // `PUT /config/security/authentication/*` writes in `config.rs`).
    ("/events/subscriptions/cleanup", &["POST"]),
    ("/events/subscriptions/setup", &["POST"]),
    ("/events/subscriptions/validate", &["POST"]),
    ("/import/entities", &["POST"]),
    ("/import/entities/cloud", &["POST"]),
    ("/import/entities/override", &["POST"]),
    ("/license/projects/limit", &["PUT"]),
    ("/proxies", &["POST"]),
    ("/proxies/deleteProxies", &["POST"]),
    ("/proxies/{key}", &["PUT"]),
    ("/registry", &["POST", "PUT"]),
    ("/registry/certificate/sign", &["POST"]),
    ("/registry/{id}", &["DELETE"]),
    ("/registry/join", &["POST"]),
    ("/registry/join/router", &["POST"]),
    ("/system/federation/sync", &["POST"]),
    ("/system/security/decrypt", &["POST"]),
    ("/system/security/encrypt", &["POST"]),
    ("/tokens/connect_agent/device", &["POST"]),
    ("/tokens/connect_agent/pairing", &["POST"]),
    ("/topology/{service}/{node}", &["DELETE"]),
    ("/users/last_login/{user}", &["PUT"]),
];

/// The built-in integration templates (IDE plugins that authorize through
/// the Access OAuth flow).
pub const TEMPLATES: &[(&str, &str, &str)] = &[
    (
        "vscode",
        "VS Code",
        "vscode://JFrog.jfrog-vscode-extension/callback",
    ),
    (
        "jetbrains",
        "JetBrains IDEs",
        "http://localhost:63342/jfrog",
    ),
    ("jfrog-cli", "JFrog CLI", "http://localhost:31415/callback"),
];

/// The routes of plan task 7.5.
pub fn routes() -> Router<SharedState> {
    let reads = Router::new()
        .route(&format!("{V1}/auth/mfa/config"), get(mfa_config))
        .route(&format!("{V1}/integrations"), get(empty_list_user))
        .route(&format!("{V1}/integrations/templates"), get(templates))
        .route(&format!("{V1}/integrations/{{id}}"), get(integration))
        .route(
            &format!("{V1}/integrations/{{id}}/test"),
            get(integration_test),
        )
        .route(
            &format!("{V1}/integrations/users/{{user}}/authorize"),
            get(user_authorizations),
        )
        .route(&format!("{V1}/oauth/providers"), get(empty_list_admin))
        .route(
            &format!("{V1}/oauth/providers/general_settings"),
            get(oauth_general_settings),
        )
        .route(
            &format!("{V1}/oauth/providers/{{name}}"),
            get(oauth_provider),
        )
        .route(&format!("{V1}/proxies"), get(empty_list_admin))
        .route(
            &format!("{V1}/proxies/getNonAdminProxies"),
            get(empty_list_user),
        )
        .route(&format!("{V1}/proxies/proxyKeys"), get(empty_list_admin))
        .route(&format!("{V1}/proxies/{{key}}"), get(proxy));
    WRITES.iter().fold(reads, |r, (path, methods)| {
        r.route(&format!("{V1}{path}"), write_router(methods))
    })
}

fn write_router(methods: &[&str]) -> MethodRouter<SharedState> {
    methods.iter().fold(MethodRouter::new(), |r, m| match *m {
        "POST" => r.merge(post(refuse)),
        "PUT" => r.merge(put(refuse)),
        "DELETE" => r.merge(delete(refuse)),
        "HEAD" => r.merge(head(refuse)),
        other => panic!("unsupported method {other}"),
    })
}

/// The refusal message of an unsupported write.
pub fn refusal_message(method: &Method, path: &str) -> String {
    format!("{method} {path} is not supported by this server")
}

async fn refuse(CompatAdmin(_): CompatAdmin, method: Method, uri: Uri) -> AccessError {
    AccessError::new(
        StatusCode::BAD_REQUEST,
        refusal_message(&method, uri.path()),
    )
}

async fn mfa_config(CompatUser(_): CompatUser) -> Json<Value> {
    Json(json!({ "authenticators": [] }))
}

async fn empty_list_user(CompatUser(_): CompatUser) -> Json<Value> {
    Json(json!([]))
}

async fn empty_list_admin(CompatAdmin(_): CompatAdmin) -> Json<Value> {
    Json(json!([]))
}

/// The integration templates document.
pub fn templates_doc() -> Value {
    Value::Array(
        TEMPLATES
            .iter()
            .map(|(id, name, redirect_uri)| {
                json!({
                    "id": id,
                    "name": name,
                    "redirect_uri": redirect_uri,
                    "scope": "applied-permissions/user",
                })
            })
            .collect(),
    )
}

async fn templates(CompatUser(_): CompatUser) -> Json<Value> {
    Json(templates_doc())
}

async fn integration(CompatUser(_): CompatUser, Path(id): Path<String>) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Integration not found. clientId: {id}"),
    )
}

async fn integration_test(CompatUser(_): CompatUser, Path(_id): Path<String>) -> AccessError {
    AccessError::new(
        StatusCode::BAD_REQUEST,
        "client_id does not match authenticated entity.",
    )
}

/// `Ok(())` when `requested` names the caller, otherwise the `400` answer.
pub fn check_own_username(caller: &str, requested: &str) -> Result<(), AccessError> {
    if caller == requested {
        Ok(())
    } else {
        Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            format!("username does not match authenticated entity. username: {requested}"),
        ))
    }
}

async fn user_authorizations(
    CompatUser(user): CompatUser,
    Path(requested): Path<String>,
) -> Result<Json<Value>, AccessError> {
    check_own_username(&user.username, &requested)?;
    Ok(Json(json!([])))
}

async fn oauth_general_settings(CompatUser(_): CompatUser) -> Json<Value> {
    Json(json!({ "enabled": false }))
}

async fn oauth_provider(CompatAdmin(_): CompatAdmin, Path(name): Path<String>) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("oauth setting not found. name: {name}"),
    )
}

async fn proxy(CompatAdmin(_): CompatAdmin, Path(key): Path<String>) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("Proxy configuration not found for key: {key}"),
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_write_has_a_known_method() {
        for (path, methods) in WRITES {
            assert!(path.starts_with('/'), "{path}");
            assert!(!methods.is_empty(), "{path}");
            let _ = write_router(methods);
        }
    }

    #[test]
    fn routes_build_without_conflicts() {
        let _ = routes();
    }

    #[test]
    fn write_paths_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for (path, _) in WRITES {
            assert!(seen.insert(*path), "duplicate {path}");
        }
    }

    #[test]
    fn templates_have_the_required_fields() {
        let doc = templates_doc();
        let items = doc.as_array().unwrap();
        assert!(!items.is_empty());
        for t in items {
            for f in ["id", "name", "redirect_uri"] {
                assert!(t[f].is_string(), "{f} in {t}");
            }
        }
    }

    #[test]
    fn own_username_passes_others_are_refused() {
        assert!(check_own_username("alice", "alice").is_ok());
        let err = check_own_username("alice", "bob").unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            err.entries[0].message,
            "username does not match authenticated entity. username: bob"
        );
    }

    #[test]
    fn refusal_names_method_and_path() {
        assert_eq!(
            refusal_message(&Method::POST, "/access/api/v1/registry"),
            "POST /access/api/v1/registry is not supported by this server"
        );
    }

    #[test]
    #[should_panic(expected = "unsupported method")]
    fn unknown_method_panics() {
        let _ = write_router(&["PATCH"]);
    }
}
