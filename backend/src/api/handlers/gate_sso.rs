//! Gate sign-in (Indentia): an Arsenal session for the user the platform
//! gateway already authenticated.
//!
//! Behind the Indentia using-zone host gate (Kong `tenant-resolver`) every
//! request carries the gate session's identity in `X-Auth-Request-Email`,
//! `-Subject`, `-Preferred-Username` and `-User`, and the user's tenant roles
//! in `X-Authz-Roles` (the oauth2-proxy convention); the gate removes any copy
//! a client sent before it sets them. `POST /api/v1/auth/sso/gate` turns that
//! identity into an Arsenal session: the account is found or created as an
//! OIDC sign-in would (`AuthProvider::Oidc`, external id = the IdP subject),
//! bound to the gate's own provider id [`GATE_PROVIDER_ID`] (#5483) so the
//! gate can never sign in to an account another OIDC provider created, and
//! the usual auth cookies are set, so the login page signs the user in
//! without asking again. The subject header is mandatory: the e-mail is not
//! a stable, provider-unique subject.
//!
//! The identity headers count only when the request also carries
//! `X-Arsenal-Gate-Secret` equal to `GATE_SSO_SECRET`. The front
//! (arsenal-web) sets that header, replacing any copy a client sent, only on
//! requests carrying Kong's `X-Arsenal-Gate-Marker`; on any other request it
//! clears the identity headers and sends no secret, so a caller that bypasses
//! the gate cannot assert an identity. A NetworkPolicy admits only Kong's
//! proxy pods to the front (`deploy/gate-sso/`).
//! The settings live in `Config` (`GATE_SSO_*`; startup fails when enabled
//! with a secret under 32 characters); unless enabled, the endpoint answers
//! 404. The route sits behind the login rate limiter.
//!
//! `GATE_SSO_ADMIN_ROLES` (comma separated, optional) makes the tenant roles
//! the owner of the admin flag of every gate account: a user holding one of
//! those roles is an administrator, and a user who no longer holds one loses
//! the flag at the next gate sign-in, whatever an operator set by hand. Left
//! unset, the gate never touches the flag and operators manage it. The
//! break-glass administrator is a local (password) account, which the gate
//! never signs in to (accounts are bound to [`GATE_PROVIDER_ID`]).
//!
//! Other tenant roles grant local roles only by exact name
//! (`developers`, `readonly`, `deployers`, `artifact-publishers`, see
//! [`crate::services::auth_service::FEDERATED_GROUP_ROLES`]); a sign-in sets
//! those roles (plus `user`, and `admin` when admin roles are configured) and
//! keeps any other role an operator assigned.

use std::sync::Arc;

use axum::{
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::post,
    Router,
};

use crate::api::extractors::{request_scheme_is_https, Json};
use crate::api::handlers::auth::set_auth_cookies;
use crate::api::SharedState;
use crate::error::{AppError, Result};
use crate::models::user::AuthProvider;
use crate::services::audit_service::{
    audit_fire_and_forget, federated_login_details, AuditAction, AuditEntry, ResourceType,
};
use crate::services::auth_service::{AuthService, FederatedCredentials, PasswordOnlyRefusal};
use crate::services::metrics_service::{
    record_auth_failure_for_error, AuthFailureReason, AuthFailureSurface,
};

/// Set by the front on every proxied request; proves the request came
/// through the gate.
pub const SECRET_HEADER: &str = "x-arsenal-gate-secret";
const EMAIL_HEADER: &str = "x-auth-request-email";
const SUBJECT_HEADER: &str = "x-auth-request-subject";
const USERNAME_HEADER: &str = "x-auth-request-preferred-username";
const NAME_HEADER: &str = "x-auth-request-user";
const ROLES_HEADER: &str = "x-authz-roles";
/// Group carried by a user holding one of `GATE_SSO_ADMIN_ROLES`; it is the
/// `required_admin_group` of every sign-in while admin roles are configured.
const ADMIN_GROUP: &str = "arsenal-gate-admin";
/// Provider tag in the audit trail.
const PROVIDER: &str = "gate";
/// `users.auth_provider_id` of every account the gate signs in to. Not an
/// `oidc_configs` row: a fixed id of the gate's own, so the account match
/// (`auth_provider`, `auth_provider_id`, `external_id`) never claims an
/// account of a configured OIDC provider, nor an unattributed one.
pub const GATE_PROVIDER_ID: uuid::Uuid =
    uuid::Uuid::from_u128(0x67617465_0000_4000_8000_000000000001);

/// `POST /gate`, mounted under `/api/v1/auth/sso`.
pub fn router() -> Router<SharedState> {
    Router::new().route("/gate", post(gate_login))
}

/// Gate sign-in settings, from [`crate::config::Config`] (`GATE_SSO_*`,
/// validated at startup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateSsoConfig {
    secret: String,
    admin_roles: Vec<String>,
}

impl GateSsoConfig {
    /// `None` (gate sign-in off) unless enabled with a non-empty secret.
    pub fn from_values(
        enabled: Option<&str>,
        secret: Option<&str>,
        admin_roles: Option<&str>,
    ) -> Option<Self> {
        if !matches!(enabled.map(str::trim), Some("true") | Some("1")) {
            return None;
        }
        let secret = secret.map(str::trim).filter(|s| !s.is_empty())?.to_string();
        Some(Self {
            secret,
            admin_roles: split_list(admin_roles.unwrap_or("")),
        })
    }

    /// The settings of a running server: `None` unless enabled with a secret.
    pub fn from_config(config: &crate::config::Config) -> Option<Self> {
        if !config.gate_sso_enabled {
            return None;
        }
        Some(Self {
            secret: config.gate_sso_secret.clone()?,
            admin_roles: config.gate_sso_admin_roles.clone(),
        })
    }
}

/// The identity the gate asserted for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateIdentity {
    pub subject: String,
    pub email: String,
    pub username: String,
    pub display_name: Option<String>,
    pub roles: Vec<String>,
}

impl GateIdentity {
    /// The federated credentials of this sign-in. With admin roles
    /// configured, admin is granted to a holder of one of them and taken away
    /// from everyone else (`required_admin_group` is always set, so the sync
    /// resolves `is_admin` to true or false); without, the flag is left alone.
    pub fn credentials(&self, cfg: &GateSsoConfig) -> FederatedCredentials {
        let is_admin = self
            .roles
            .iter()
            .any(|r| cfg.admin_roles.iter().any(|a| a.eq_ignore_ascii_case(r)));
        let mut groups = self.roles.clone();
        if is_admin {
            groups.push(ADMIN_GROUP.to_string());
        }
        FederatedCredentials {
            external_id: self.subject.clone(),
            username: self.username.clone(),
            email: self.email.clone(),
            display_name: self.display_name.clone(),
            groups,
            required_admin_group: (!cfg.admin_roles.is_empty()).then(|| ADMIN_GROUP.to_string()),
            auto_create_users: true,
            provider_id: Some(GATE_PROVIDER_ID),
            exact_role_groups: true,
        }
    }
}

fn split_list(v: &str) -> Vec<String> {
    v.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Read the gate's identity, refusing a request without the front's secret,
/// without an e-mail address or without a subject.
pub fn gate_identity(headers: &HeaderMap, cfg: &GateSsoConfig) -> Result<GateIdentity> {
    let presented = header(headers, SECRET_HEADER).unwrap_or("");
    if !constant_time_eq(presented.as_bytes(), cfg.secret.as_bytes()) {
        return Err(AppError::Authentication(
            "This request did not come through the gateway".to_string(),
        ));
    }
    let email = header(headers, EMAIL_HEADER)
        .ok_or_else(|| AppError::Authentication("No gateway identity on this request".to_string()))?
        .to_string();
    let subject = header(headers, SUBJECT_HEADER)
        .ok_or_else(|| AppError::Authentication("No gateway subject on this request".to_string()))?
        .to_string();
    Ok(GateIdentity {
        subject,
        username: header(headers, USERNAME_HEADER)
            .unwrap_or(&email)
            .to_string(),
        display_name: header(headers, NAME_HEADER).map(String::from),
        roles: header(headers, ROLES_HEADER)
            .map(split_list)
            .unwrap_or_default(),
        email,
    })
}

async fn audit(
    state: &SharedState,
    action: AuditAction,
    user_id: Option<uuid::Uuid>,
    username: &str,
) {
    let mut entry = AuditEntry::new(action, ResourceType::User)
        .details(federated_login_details(
            PROVIDER,
            serde_json::json!({ "username": username }),
        ))
        .with_request_client_ip()
        .actor_name(username.to_string());
    if let Some(id) = user_id {
        entry = entry.user(id).resource(id);
    }
    audit_fire_and_forget(state.db.clone(), entry).await;
}

fn record_failure(err: &AppError, reason: AuthFailureReason) {
    record_auth_failure_for_error(AuthFailureSurface::Sso, err, reason);
}

async fn gate_login(State(state): State<SharedState>, headers: HeaderMap) -> Result<Response> {
    let cfg = GateSsoConfig::from_config(&state.config);
    gate_login_with(state, headers, cfg).await
}

/// The sign-in itself, with the settings passed in (tests use fixed ones).
pub async fn gate_login_with(
    state: SharedState,
    headers: HeaderMap,
    cfg: Option<GateSsoConfig>,
) -> Result<Response> {
    let cfg = cfg.ok_or_else(|| AppError::NotFound("Gate sign-in is not enabled".to_string()))?;
    let identity = gate_identity(&headers, &cfg)
        .inspect_err(|e| record_failure(e, AuthFailureReason::InvalidToken))?;

    let auth_service = AuthService::new(state.db.clone(), Arc::new(state.config.clone()));
    let (user, tokens) = match auth_service
        .authenticate_federated(AuthProvider::Oidc, identity.credentials(&cfg))
        .await
    {
        Ok(result) => result,
        Err(e) => {
            record_failure(&e, AuthFailureReason::Scope);
            audit(&state, AuditAction::LoginFailed, None, &identity.username).await;
            return Err(e);
        }
    };

    // An account with TOTP enrolled gets the same challenge as every other
    // sign-in (#5484): a pending token and no session.
    if auth_service.password_only_refusal(&user).await?
        == Some(PasswordOnlyRefusal::SecondFactorRequired)
    {
        let totp_token = auth_service.generate_totp_pending_token(&user)?;
        let body = serde_json::json!({
            "access_token": "",
            "refresh_token": "",
            "token_type": "Bearer",
            "expires_in": tokens.expires_in,
            "must_change_password": user.must_change_password,
            "totp_required": true,
            "totp_token": totp_token,
        });
        return Ok(Json(body).into_response());
    }

    audit(&state, AuditAction::Login, Some(user.id), &user.username).await;

    let body = serde_json::json!({
        "access_token": tokens.access_token,
        "refresh_token": tokens.refresh_token,
        "token_type": "Bearer",
        "expires_in": tokens.expires_in,
    });
    let mut response = Json(body).into_response();
    set_auth_cookies(
        response.headers_mut(),
        &tokens.access_token,
        &tokens.refresh_token,
        tokens.expires_in,
        request_scheme_is_https(&headers),
    );
    Ok(response)
}

#[cfg(ak_test_shard = "handlers-1")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn cfg(roles: &str) -> GateSsoConfig {
        GateSsoConfig::from_values(Some("true"), Some("s3cret-value"), Some(roles)).unwrap()
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn off_unless_enabled_with_a_secret() {
        assert_eq!(GateSsoConfig::from_values(None, Some("x"), None), None);
        assert_eq!(
            GateSsoConfig::from_values(Some("false"), Some("x"), None),
            None
        );
        assert_eq!(GateSsoConfig::from_values(Some("true"), None, None), None);
        assert_eq!(
            GateSsoConfig::from_values(Some("true"), Some("  "), None),
            None
        );
        let c = GateSsoConfig::from_values(Some("1"), Some("x"), Some(" admin, ,tenant_admin "))
            .unwrap();
        assert_eq!(
            c.admin_roles,
            vec!["admin".to_string(), "tenant_admin".to_string()]
        );
    }

    /// The committed front config (finding 9 of the merge review; B2/B4 of
    /// the integration review): identity headers and the secret reach the
    /// backend only for a request carrying Kong's marker (at least 32
    /// characters); everything else gets them cleared, the secret is never
    /// taken from the client, the marker is never forwarded, and Kong's
    /// X-Forwarded-Proto is passed through. The NetworkPolicy admitting only
    /// Kong's proxy pods ships next to it.
    #[test]
    fn front_config_trusts_identity_only_from_kong() {
        let conf = include_str!("../../../../deploy/gate-sso/arsenal-web-front.nginx.conf");
        let directives: Vec<&str> = conf
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        let has = |d: &str| directives.contains(&d);
        // Trust only Kong's marker, and never a short or empty one.
        assert!(has(
            "if ($http_x_arsenal_gate_marker = \"${GATE_KONG_MARKER}\") {"
        ));
        assert!(has("if ($http_x_arsenal_gate_marker !~ \"^.{32,}$\") {"));
        assert!(has("set $gate_trusted \"\";"));
        // Every identity header and the secret default to empty (dropped) and
        // are set from the request / environment only inside the trusted branch.
        for (var, header, source) in [
            (
                "$gate_email",
                "X-Auth-Request-Email",
                "$http_x_auth_request_email",
            ),
            (
                "$gate_subject",
                "X-Auth-Request-Subject",
                "$http_x_auth_request_subject",
            ),
            (
                "$gate_username",
                "X-Auth-Request-Preferred-Username",
                "$http_x_auth_request_preferred_username",
            ),
            (
                "$gate_user",
                "X-Auth-Request-User",
                "$http_x_auth_request_user",
            ),
            ("$gate_roles", "X-Authz-Roles", "$http_x_authz_roles"),
            (
                "$gate_secret",
                "X-Arsenal-Gate-Secret",
                "\"${GATE_SSO_SECRET}\"",
            ),
        ] {
            assert!(has(&format!("set {var} \"\";")), "{var} default");
            assert!(has(&format!("set {var} {source};")), "{var} trusted");
            assert!(
                has(&format!("proxy_set_header {header} {var};")),
                "{header} forwarded from {var}"
            );
            let first_set = directives
                .iter()
                .position(|d| *d == format!("set {var} {source};"))
                .unwrap();
            let trusted_if = directives
                .iter()
                .position(|d| *d == "if ($gate_trusted = \"kong\") {")
                .unwrap();
            assert!(
                first_set > trusted_if,
                "{var} set outside the trusted branch"
            );
        }
        assert!(has("proxy_set_header X-Arsenal-Gate-Marker \"\";"));
        assert!(has("proxy_set_header X-Forwarded-Proto $gate_proto;"));
        assert!(has("set $gate_proto $http_x_forwarded_proto;"));
        assert!(!directives
            .iter()
            .any(|l| l.contains("$http_x_arsenal_gate_secret")));
        assert!(!has("proxy_set_header X-Forwarded-Proto $scheme;"));

        let policy =
            include_str!("../../../../deploy/gate-sso/arsenal-web-front.networkpolicy.yaml");
        assert!(policy.contains("kind: NetworkPolicy"));
        assert!(policy.contains("app.kubernetes.io/name: arsenal-web"));
        assert!(policy.contains("app: kong") && policy.contains("component: proxy"));
    }

    #[test]
    fn settings_come_from_the_config() {
        let mut config = crate::config::Config::default();
        assert_eq!(GateSsoConfig::from_config(&config), None);
        config.gate_sso_secret = Some("s3cret-value".into());
        assert_eq!(GateSsoConfig::from_config(&config), None);
        config.gate_sso_enabled = true;
        config.gate_sso_admin_roles = vec!["tenant_admin".into()];
        assert_eq!(
            GateSsoConfig::from_config(&config),
            Some(cfg("tenant_admin"))
        );
    }

    #[test]
    fn identity_needs_the_front_secret() {
        let c = cfg("");
        let missing = headers(&[(EMAIL_HEADER, "a@example.com")]);
        assert!(matches!(
            gate_identity(&missing, &c),
            Err(AppError::Authentication(_))
        ));
        let wrong = headers(&[
            (SECRET_HEADER, "s3cret-valuX"),
            (EMAIL_HEADER, "a@example.com"),
        ]);
        assert!(matches!(
            gate_identity(&wrong, &c),
            Err(AppError::Authentication(_))
        ));
        let longer = headers(&[
            (SECRET_HEADER, "s3cret-value2"),
            (EMAIL_HEADER, "a@example.com"),
        ]);
        assert!(matches!(
            gate_identity(&longer, &c),
            Err(AppError::Authentication(_))
        ));
    }

    #[test]
    fn identity_needs_an_email() {
        let h = headers(&[(SECRET_HEADER, "s3cret-value"), (SUBJECT_HEADER, "123")]);
        assert!(matches!(
            gate_identity(&h, &cfg("")),
            Err(AppError::Authentication(_))
        ));
    }

    #[test]
    fn identity_reads_the_gate_headers() {
        let h = headers(&[
            (SECRET_HEADER, "s3cret-value"),
            (EMAIL_HEADER, "ada@example.com"),
            (SUBJECT_HEADER, "3141"),
            (USERNAME_HEADER, "ada"),
            (NAME_HEADER, "Ada Lovelace"),
            (ROLES_HEADER, "tenant.member, admin"),
        ]);
        let id = gate_identity(&h, &cfg("")).unwrap();
        assert_eq!(id.subject, "3141");
        assert_eq!(id.email, "ada@example.com");
        assert_eq!(id.username, "ada");
        assert_eq!(id.display_name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(
            id.roles,
            vec!["tenant.member".to_string(), "admin".to_string()]
        );
    }

    #[test]
    fn identity_needs_a_subject() {
        // The e-mail is no stand-in for the subject (review finding 4).
        let h = headers(&[
            (SECRET_HEADER, "s3cret-value"),
            (EMAIL_HEADER, "ada@example.com"),
        ]);
        assert!(matches!(
            gate_identity(&h, &cfg("")),
            Err(AppError::Authentication(_))
        ));
    }

    #[test]
    fn username_falls_back_to_the_email() {
        let h = headers(&[
            (SECRET_HEADER, "s3cret-value"),
            (EMAIL_HEADER, "ada@example.com"),
            (SUBJECT_HEADER, "3141"),
        ]);
        let id = gate_identity(&h, &cfg("")).unwrap();
        assert_eq!(id.subject, "3141");
        assert_eq!(id.username, "ada@example.com");
        assert_eq!(id.display_name, None);
        assert!(id.roles.is_empty());
    }

    #[test]
    fn admin_role_grants_and_revokes() {
        let id = GateIdentity {
            subject: "1".into(),
            email: "a@example.com".into(),
            username: "a".into(),
            display_name: None,
            roles: vec!["tenant.member".into(), "Tenant_Admin".into()],
        };
        let admin = id.credentials(&cfg("tenant_admin"));
        assert_eq!(admin.required_admin_group.as_deref(), Some(ADMIN_GROUP));
        assert!(admin.groups.iter().any(|g| g == ADMIN_GROUP));
        assert!(admin.auto_create_users);
        assert_eq!(admin.provider_id, Some(GATE_PROVIDER_ID));

        assert!(admin.exact_role_groups);
        let mapping = AuthService::map_groups_to_roles_exact(
            &admin.groups,
            admin.required_admin_group.as_deref(),
        );
        assert_eq!(mapping.is_admin, Some(true));

        // Admin roles configured, user no longer holds one: the sync must
        // resolve is_admin to false (B1), not leave it as it was.
        let member = id.credentials(&cfg("owner"));
        assert_eq!(member.required_admin_group.as_deref(), Some(ADMIN_GROUP));
        assert!(!member.groups.iter().any(|g| g == ADMIN_GROUP));
        let mapping = AuthService::map_groups_to_roles_exact(
            &member.groups,
            member.required_admin_group.as_deref(),
        );
        assert_eq!(mapping.is_admin, Some(false));
        assert!(!mapping.roles.contains(&"admin".to_string()));

        // No admin roles configured: the gate leaves the flag to operators.
        let none = id.credentials(&cfg(""));
        assert_eq!(none.required_admin_group, None);
        let mapping = AuthService::map_groups_to_roles_exact(&none.groups, None);
        assert_eq!(mapping.is_admin, None);
        assert!(!mapping
            .managed_roles
            .as_ref()
            .unwrap()
            .contains(&"admin".to_string()));
    }

    /// Tenant roles grant local roles by exact name only (B5): a tenant role
    /// that merely contains `developers` grants nothing.
    #[test]
    fn tenant_roles_map_by_exact_name() {
        let id = GateIdentity {
            subject: "1".into(),
            email: "a@example.com".into(),
            username: "a".into(),
            display_name: None,
            roles: vec![
                "not-developers".into(),
                "deployers-readonly".into(),
                "Developers".into(),
            ],
        };
        let creds = id.credentials(&cfg(""));
        let mapping = AuthService::map_groups_to_roles_exact(&creds.groups, None);
        assert_eq!(
            mapping.roles,
            vec!["developer".to_string(), "user".to_string()]
        );
        let managed = mapping.managed_roles.unwrap();
        for role in ["developer", "reader", "deployer", "publisher", "user"] {
            assert!(managed.contains(&role.to_string()), "{role}");
        }
        assert!(!managed.contains(&"repository-owner".to_string()));
    }

    /// Against a database: the first sign-in creates the account and sets the
    /// session cookies, the next one finds the same account, an admin role
    /// makes it an administrator, and a request without the secret is refused.
    #[tokio::test]
    async fn gate_sign_in_against_the_database() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(pool) = tdh::try_pool().await else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("gate-sso-{}", uuid::Uuid::new_v4()));
        let state = tdh::build_state(pool.clone(), dir.to_string_lossy().as_ref());
        let subject = format!("gate-{}", uuid::Uuid::new_v4());
        let email = format!("{subject}@example.com");
        let c = cfg("tenant_admin");
        let with_roles = |roles: &str| {
            headers(&[
                (SECRET_HEADER, "s3cret-value"),
                (EMAIL_HEADER, &email),
                (SUBJECT_HEADER, &subject),
                (USERNAME_HEADER, &subject),
                (ROLES_HEADER, roles),
            ])
        };

        let first = gate_login_with(state.clone(), with_roles("tenant.member"), Some(c.clone()))
            .await
            .unwrap();
        assert_eq!(first.status(), axum::http::StatusCode::OK);
        let cookies: Vec<_> = first
            .headers()
            .get_all(axum::http::header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        assert!(cookies.iter().any(|c| c.starts_with("ak_access_token=")));
        assert!(cookies.iter().any(|c| c.starts_with("ak_refresh_token=")));

        let row: (uuid::Uuid, bool) =
            arsenal_store::query_as("SELECT id, is_admin FROM users WHERE username = $1")
                .bind(&subject)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!row.1);

        gate_login_with(
            state.clone(),
            with_roles("tenant.member,tenant_admin"),
            Some(c.clone()),
        )
        .await
        .unwrap();
        let again: (uuid::Uuid, bool) =
            arsenal_store::query_as("SELECT id, is_admin FROM users WHERE username = $1")
                .bind(&subject)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(again.0, row.0);
        assert!(again.1);

        // An operator assigns a role the gate does not manage; the admin role
        // is then removed at the IdP. The next sign-in demotes the account
        // (B1) and keeps the operator's role (B5).
        arsenal_store::query(
            "INSERT INTO user_roles (user_id, role_id) \
             SELECT $1, id FROM roles WHERE name = 'repository-owner' ON CONFLICT DO NOTHING",
        )
        .bind(row.0)
        .execute(&pool)
        .await
        .unwrap();
        gate_login_with(
            state.clone(),
            with_roles("tenant.member,not-developers"),
            Some(c.clone()),
        )
        .await
        .unwrap();
        let demoted: bool = arsenal_store::query_scalar("SELECT is_admin FROM users WHERE id = $1")
            .bind(row.0)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(
            !demoted,
            "losing the admin role at the IdP must remove admin"
        );
        let roles: Vec<String> = arsenal_store::query_scalar(
            "SELECT r.name::text FROM user_roles ur JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = $1 ORDER BY r.name",
        )
        .bind(row.0)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(roles.contains(&"repository-owner".to_string()), "{roles:?}");
        assert!(!roles.contains(&"admin".to_string()), "{roles:?}");
        assert!(!roles.contains(&"developer".to_string()), "{roles:?}");

        let mut no_secret = with_roles("tenant.member");
        no_secret.remove(SECRET_HEADER);
        assert!(matches!(
            gate_login_with(state.clone(), no_secret, Some(c)).await,
            Err(AppError::Authentication(_))
        ));
        assert!(matches!(
            gate_login_with(state, with_roles(""), None).await,
            Err(AppError::NotFound(_))
        ));
    }

    /// The gate never signs in to an account another OIDC provider created,
    /// nor to an unattributed one, even when the subjects collide (#5483).
    #[tokio::test]
    async fn gate_sign_in_does_not_claim_foreign_oidc_accounts() {
        use crate::api::handlers::test_db_helpers as tdh;
        let Some(pool) = tdh::try_pool().await else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("gate-sso-{}", uuid::Uuid::new_v4()));
        let state = tdh::build_state(pool.clone(), dir.to_string_lossy().as_ref());
        let c = cfg("tenant_admin");
        for foreign in [Some(uuid::Uuid::new_v4()), None] {
            let subject = format!("shared-sub-{}", uuid::Uuid::new_v4());
            let victim = format!("victim-{}", uuid::Uuid::new_v4().simple());
            let victim_id: uuid::Uuid = arsenal_store::query_scalar(
                "INSERT INTO users (username, email, auth_provider, external_id, auth_provider_id, is_admin) \
                 VALUES ($1, $2, 'oidc', $3, $4, false) RETURNING id",
            )
            .bind(&victim)
            .bind(format!("{victim}@example.com"))
            .bind(&subject)
            .bind(foreign)
            .fetch_one(&pool)
            .await
            .unwrap();
            let h = headers(&[
                (SECRET_HEADER, "s3cret-value"),
                (EMAIL_HEADER, "attacker@example.com"),
                (SUBJECT_HEADER, &subject),
                (USERNAME_HEADER, &format!("gate-{victim}")),
                (ROLES_HEADER, "tenant_admin"),
            ]);
            let signed_in_as = match gate_login_with(state.clone(), h, Some(c.clone())).await {
                Ok(_) => arsenal_store::query_scalar::<_, uuid::Uuid>(
                    "SELECT id FROM users WHERE external_id = $1 AND auth_provider_id = $2",
                )
                .bind(&subject)
                .bind(GATE_PROVIDER_ID)
                .fetch_optional(&pool)
                .await
                .unwrap(),
                Err(_) => None,
            };
            assert_ne!(signed_in_as, Some(victim_id), "foreign = {foreign:?}");
            let victim_admin: bool =
                arsenal_store::query_scalar("SELECT is_admin FROM users WHERE id = $1")
                    .bind(victim_id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert!(
                !victim_admin,
                "the victim must not be made admin ({foreign:?})"
            );
        }
    }
}
