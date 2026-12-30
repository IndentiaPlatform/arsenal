//! Access UI identity-provider views (plan task 12.2, REQ-ACCESS-061).
//!
//! Admin-only reads. LDAP settings and groups reuse the v1 Access handlers
//! (same shapes and messages); SAML and OIDC reuse theirs with the UI's
//! not-found wording. OAuth SSO is the fork's native OIDC login
//! (`oidc_configs`), listed without the client secret. Crowd is not
//! integrated (the v1 document, camel-cased). `saml/key/public` is the
//! Access root certificate as PEM: a public certificate, no key.
//! An OIDC provider's claims would need the fork to fetch its discovery
//! document on request; it does not (no outbound fetch from a UI read), so
//! that view answers the original's discovery failure.

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, MethodRouter},
    Json, Router,
};
use base64::Engine;
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::access::authconfig::{crowd_doc, saml_general};
use crate::compat::access::{certs, ldap, oidc, saml};
use crate::compat::auth::CompatAdmin;
use crate::compat::error::AccessError;
use crate::error::AppError;

use super::views::ACCESS_UI;
use super::{rename_404, ui_route};

type AccessResult<T> = Result<T, AccessError>;

/// The identity-provider view routes.
pub fn routes() -> Router<SharedState> {
    let views: Vec<(&str, MethodRouter<SharedState>)> = vec![
        ("/crowd", get(crowd)),
        ("/ldap/settings", get(ldap::list_settings)),
        ("/ldap/settings/{key}", get(ldap::get_setting)),
        ("/ldap/groups", get(ldap::list_groups)),
        ("/ldap/groups/strategy", get(ldap::strategy)),
        ("/ldap/groups/{name}", get(ldap::get_group)),
        ("/saml", get(saml::list)),
        ("/saml/general_settings", get(saml_general)),
        ("/saml/key/public", get(saml_public_key)),
        ("/saml/{name}", get(saml_one)),
        ("/oidc", get(oidc::list_providers)),
        ("/oidc/templates", get(oidc_templates)),
        ("/oidc/{name}", get(oidc_one)),
        ("/oidc/{name}/claims", get(oidc_claims)),
        (
            "/oidc/{name}/identity_mappings/{mapping}",
            get(oidc_mapping),
        ),
        ("/oauth/providers", get(oauth_providers)),
        ("/oauth/providers/general_settings", get(oauth_general)),
        ("/oauth/providers/{name}", get(oauth_one)),
    ];
    views.into_iter().fold(Router::new(), |r, (p, m)| {
        ui_route(r, &format!("{ACCESS_UI}{p}"), m)
    })
}

/// `snake_case` → `camelCase`.
pub fn camel(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = false;
    for c in key.chars() {
        match (c, upper) {
            ('_', _) => upper = true,
            (c, true) => {
                out.extend(c.to_uppercase());
                upper = false;
            }
            (c, false) => out.push(c),
        }
    }
    out
}

/// The top-level keys of `doc` camel-cased.
pub fn camel_keys(doc: Value) -> Value {
    match doc {
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, v)| (camel(&k), v)).collect()),
        other => other,
    }
}

async fn crowd(CompatAdmin(_): CompatAdmin) -> Json<Value> {
    Json(camel_keys(crowd_doc()))
}

async fn saml_one(
    state: State<SharedState>,
    admin: CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    let msg = format!("saml setting not found. key: {name}");
    rename_404(saml::get_one(state, admin, Path(name)).await, msg)
}

/// The certificate PEM of the SAML service provider: the Access root.
async fn saml_public_key(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Response> {
    let doc = certs::certificates(&state.db).await?;
    let der = certs::stored_der(&doc, certs::Which::Root)
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .ok_or_else(|| {
            AccessError::new(StatusCode::INTERNAL_SERVER_ERROR, "certificate missing")
        })?;
    Ok((
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        saml::to_pem(&der),
    )
        .into_response())
}

/// The provider templates the UI offers when adding an OIDC integration.
pub fn oidc_templates_doc() -> Value {
    let t = |provider: &str, issuer: &str| {
        json!({
            "provider_type": provider,
            "issuer_url": issuer,
            "enable_permissive_configuration": false,
        })
    };
    json!([
        t("GitHub", "https://token.actions.githubusercontent.com"),
        t("GitLab", "https://gitlab.com"),
        t("Azure", "https://login.microsoftonline.com/<tenant>/v2.0"),
        t("Generic OpenID Connect", ""),
    ])
}

async fn oidc_templates(CompatAdmin(_): CompatAdmin) -> Json<Value> {
    Json(oidc_templates_doc())
}

async fn oidc_one(
    state: State<SharedState>,
    admin: CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    let msg = format!("OIDC setting not found. name: {name}");
    rename_404(oidc::get_provider(state, admin, Path(name)).await, msg)
}

async fn oidc_claims(CompatAdmin(_): CompatAdmin, Path(name): Path<String>) -> AccessError {
    AccessError::new(
        StatusCode::BAD_REQUEST,
        format!("Failed to retrieve OIDC Discovery for config `{name}` "),
    )
}

async fn oidc_mapping(
    state: State<SharedState>,
    admin: CompatAdmin,
    Path((provider, mapping)): Path<(String, String)>,
) -> AccessResult<Json<Value>> {
    let msg = format!("Identity mapping `{mapping}` under `{provider}` does not exist");
    let found = oidc::get_mapping(state, admin, Path((provider, mapping))).await;
    rename_404(found, msg)
}

/// One native OIDC login provider as the UI's OAuth view shows it. The
/// client secret never leaves the database.
pub fn oauth_doc(name: &str, issuer: &str, client_id: &str, enabled: bool) -> Value {
    json!({
        "name": name,
        "providerType": "openId",
        "enabled": enabled,
        "id": client_id,
        "basicUrl": issuer,
        "apiUrl": issuer,
    })
}

async fn oauth_rows(
    state: &SharedState,
    name: Option<&str>,
) -> AccessResult<Vec<(String, String, String, bool)>> {
    arsenal_store::query_as(
        "SELECT name, issuer_url, client_id, is_enabled FROM oidc_configs \
         WHERE ($1::text IS NULL OR name = $1) ORDER BY name",
    )
    .bind(name)
    .fetch_all(&state.db)
    .await
    .map_err(|e| AppError::Database(e.to_string()).into())
}

async fn oauth_providers(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let rows = oauth_rows(&state, None).await?;
    Ok(Json(Value::Array(
        rows.iter()
            .map(|(n, i, c, e)| oauth_doc(n, i, c, *e))
            .collect(),
    )))
}

async fn oauth_one(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
    Path(name): Path<String>,
) -> AccessResult<Json<Value>> {
    oauth_rows(&state, Some(&name))
        .await?
        .first()
        .map(|(n, i, c, e)| Json(oauth_doc(n, i, c, *e)))
        .ok_or_else(|| {
            AccessError::new(
                StatusCode::NOT_FOUND,
                format!("oauth setting not found. name: {name}"),
            )
        })
}

/// The OAuth general settings: enabled when a native provider is.
pub fn oauth_general_doc(any_enabled: bool) -> Value {
    let mut m = Map::new();
    m.insert("enabled".into(), json!(any_enabled));
    m.insert("persistUsers".into(), json!(true));
    m.insert("allowUserToAccessProfile".into(), json!(false));
    Value::Object(m)
}

async fn oauth_general(
    State(state): State<SharedState>,
    CompatAdmin(_): CompatAdmin,
) -> AccessResult<Json<Value>> {
    let rows = oauth_rows(&state, None).await?;
    Ok(Json(oauth_general_doc(rows.iter().any(|r| r.3))))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crowd_view_is_camel_cased() {
        let doc = camel_keys(crowd_doc());
        for key in [
            "enableIntegration",
            "sessionValidationInterval",
            "useDefaultProxy",
            "autoUserCreation",
        ] {
            assert!(doc.get(key).is_some(), "{key}: {doc}");
        }
        assert!(doc.get("enable_integration").is_none());
        assert_eq!(camel("a_b_c"), "aBC");
        assert_eq!(camel("plain"), "plain");
        assert_eq!(camel_keys(json!([1])), json!([1]));
    }

    #[test]
    fn templates_offer_github_with_the_ui_fields() {
        let doc = oidc_templates_doc();
        let list = doc.as_array().unwrap();
        assert!(list.iter().any(|t| t["provider_type"] == "GitHub"));
        for t in list {
            for key in [
                "issuer_url",
                "provider_type",
                "enable_permissive_configuration",
            ] {
                assert!(t.get(key).is_some(), "{key}");
            }
        }
    }

    #[test]
    fn oauth_doc_never_carries_a_secret() {
        let doc = oauth_doc("kc", "https://idp", "client", true);
        assert_eq!(doc["name"], "kc");
        assert_eq!(doc["enabled"], true);
        assert!(!doc.to_string().to_lowercase().contains("secret"));
        assert_eq!(oauth_general_doc(false)["enabled"], false);
    }

    #[test]
    fn routes_build_without_conflicts() {
        let _ = routes();
    }
}
