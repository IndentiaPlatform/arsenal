//! Plan task 5.6 (REQ-ACCESS-079): the Artifactory password-settings
//! read-out and the OAuth2 login provider list.
//!
//! - `GET /artifactory/api/security/passwordSettings` derives both policies
//!   from the native configuration: the expiration policy from
//!   `PASSWORD_EXPIRY_DAYS` (the same switch task 1.2's expire route uses) and
//!   the expiry mails (`PASSWORD_EXPIRY_WARNING_DAYS` with SMTP configured).
//!   The fork has no self-service password reset, so the reset policy is
//!   reported off with zero limits.
//! - `GET /artifactory/api/oauth2/loginRequest` and `.../loginRequestPlatform`
//!   list the enabled native OIDC login providers (`oidc_configs`) as
//!   `[{name,type,url}]`. `url` is the IdP's authorise endpoint (from its
//!   discovery document, fetched through the native SSRF-vetted SSO client)
//!   carrying `client_id`, `redirect_uri`, `response_type` and `scope`. No
//!   login state is minted by a read: a login completes only through the
//!   native `/api/v1/auth/sso/oidc/<id>/login` start, which binds its state
//!   to the browser; a callback without such state is refused (fail closed).
//!   A provider whose discovery fails, or whose authorise endpoint is not
//!   https, is left out of the list.
//!
//! Both reads need an authenticated caller; nothing here writes.

use axum::{extract::State, routing::get, Json, Router};
use serde_json::{json, Value};

use crate::api::handlers::sso::{
    fetch_oidc_discovery, oidc_request_scope, resolve_oidc_redirect_uri, OidcBaseUrl,
};
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::services::auth_config_service::{AuthConfigService, OidcConfigResponse};

/// The routes of plan task 5.6.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/artifactory/api/security/passwordSettings",
            get(password_settings),
        )
        // `GET oauth2/loginRequest` is anonymous (REQ-LATER-MISC-017): it is
        // `compat::later::misc`'s edge route, which lists [`providers`].
        .route(
            "/artifactory/api/oauth2/loginRequestPlatform",
            get(login_request),
        )
}

/// The password-settings document of the native configuration.
pub fn password_settings_doc(expiry_days: u32, notify_by_email: bool) -> Value {
    json!({
        "expirationPolicy": {
            "enabled": expiry_days > 0,
            "passwordMaxAge": expiry_days,
            "notifyByEmail": expiry_days > 0 && notify_by_email,
        },
        "resetPolicy": {
            "enabled": false,
            "maxAttemptsPerAddress": 0,
            "timeToBlockInMinutes": 0,
        },
    })
}

/// `GET /artifactory/api/security/passwordSettings`.
pub async fn password_settings(
    State(state): State<SharedState>,
    CompatUser(_): CompatUser,
) -> Json<Value> {
    let c = &state.config;
    let mails = c.smtp_host.is_some() && !c.password_expiry_warning_days.is_empty();
    Json(password_settings_doc(c.password_expiry_days, mails))
}

/// The authorise URL of one provider, or `None` when the endpoint is not an
/// absolute https URL (a plain-http authorise endpoint is never handed out).
pub fn authorise_url(
    endpoint: &str,
    client_id: &str,
    redirect_uri: &str,
    scope: &str,
) -> Option<String> {
    let parsed = url::Url::parse(endpoint).ok()?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return None;
    }
    let mut url = parsed;
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", scope);
    Some(url.into())
}

/// One list entry of an enabled provider whose authorise endpoint is known.
pub fn login_entry(provider: &OidcConfigResponse, endpoint: &str, base_url: &str) -> Option<Value> {
    let redirect = resolve_oidc_redirect_uri(&provider.attribute_mapping, &provider.id, base_url);
    let url = authorise_url(
        endpoint,
        &provider.client_id,
        &redirect,
        &oidc_request_scope(&provider.scopes),
    )?;
    Some(json!({ "name": provider.name, "type": "openId", "url": url }))
}

/// `GET /artifactory/api/oauth2/loginRequest[Platform]`.
pub async fn login_request(
    State(state): State<SharedState>,
    CompatUser(_): CompatUser,
    base_url: OidcBaseUrl,
) -> Result<Json<Value>, ArtifactoryError> {
    providers(&state, base_url.as_str()).await.map(Json)
}

/// The enabled OIDC login providers as `[{name,type,url}]`.
pub async fn providers(state: &SharedState, base_url: &str) -> Result<Value, ArtifactoryError> {
    let providers = AuthConfigService::list_oidc(&state.db)
        .await
        .map_err(ArtifactoryError::from)?;
    let mut out = Vec::new();
    for p in providers.iter().filter(|p| p.is_enabled) {
        let endpoint = match fetch_oidc_discovery(&p.issuer_url).await {
            Ok(doc) => doc
                .get("authorization_endpoint")
                .and_then(Value::as_str)
                .map(str::to_owned),
            Err(e) => {
                tracing::warn!(provider = %p.name, "OAuth login list: discovery failed: {e}");
                None
            }
        };
        if let Some(entry) = endpoint.and_then(|e| login_entry(p, &e, base_url)) {
            out.push(entry);
        }
    }
    Ok(Value::Array(out))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    #[test]
    fn password_settings_off_by_default() {
        let d = password_settings_doc(0, true);
        assert_eq!(d["expirationPolicy"]["enabled"], json!(false));
        assert_eq!(d["expirationPolicy"]["passwordMaxAge"], json!(0));
        assert_eq!(d["expirationPolicy"]["notifyByEmail"], json!(false));
        assert_eq!(d["resetPolicy"]["enabled"], json!(false));
        assert!(d["resetPolicy"]["maxAttemptsPerAddress"].is_number());
        assert!(d["resetPolicy"]["timeToBlockInMinutes"].is_number());
    }

    #[test]
    fn password_settings_follow_expiry_and_mail() {
        let d = password_settings_doc(90, true);
        assert_eq!(d["expirationPolicy"]["enabled"], json!(true));
        assert_eq!(d["expirationPolicy"]["passwordMaxAge"], json!(90));
        assert_eq!(d["expirationPolicy"]["notifyByEmail"], json!(true));
        let d = password_settings_doc(90, false);
        assert_eq!(d["expirationPolicy"]["notifyByEmail"], json!(false));
    }

    #[test]
    fn authorise_url_requires_https() {
        assert!(authorise_url("http://idp.example/auth", "c", "https://r", "openid").is_none());
        assert!(authorise_url("not a url", "c", "https://r", "openid").is_none());
        let u = authorise_url(
            "https://idp.example/auth?x=1",
            "my client",
            "https://ak.example/cb",
            "openid email",
        )
        .unwrap();
        assert!(u.starts_with("https://idp.example/auth?x=1&client_id=my+client&redirect_uri="));
        assert!(u.contains("redirect_uri=https%3A%2F%2Fak.example%2Fcb"));
        assert!(u.contains("response_type=code"));
        assert!(!u.contains("state="));
    }

    fn provider(mapping: Value) -> OidcConfigResponse {
        OidcConfigResponse {
            id: Uuid::nil(),
            name: "corp".into(),
            issuer_url: "https://idp.example".into(),
            client_id: "cid".into(),
            has_secret: true,
            scopes: vec![],
            attribute_mapping: mapping,
            is_enabled: true,
            auto_create_users: false,
            pkce_enabled: false,
            map_groups_to_groups: false,
            allow_legacy_rsa_keys: false,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn login_entry_matches_spec_shape() {
        let e = login_entry(
            &provider(json!({})),
            "https://idp.example/authorize",
            "https://ak.example",
        )
        .unwrap();
        assert_eq!(e["name"], json!("corp"));
        assert_eq!(e["type"], json!("openId"));
        let url = e["url"].as_str().unwrap();
        let re = regex::Regex::new("^https://.*[?&]client_id=.*[?&]redirect_uri=").unwrap();
        assert!(re.is_match(url), "{url}");
        assert!(url.contains("%2Fapi%2Fv1%2Fauth%2Fsso%2Foidc%2Fcallback"));
        // A configured redirect_uri wins over the derived one.
        let e = login_entry(
            &provider(json!({"redirect_uri": "https://x.example/cb"})),
            "https://idp.example/authorize",
            "https://ak.example",
        )
        .unwrap();
        assert!(e["url"]
            .as_str()
            .unwrap()
            .contains("redirect_uri=https%3A%2F%2Fx.example%2Fcb"));
        assert!(login_entry(&provider(json!({})), "http://idp/a", "https://ak").is_none());
    }
}
