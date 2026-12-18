//! How the web UI's sign-in page offers single sign-on.
//!
//! With an OIDC or SAML provider enabled, an administrator picks one of three
//! modes for `/login`:
//!
//! * [`LoginMode::Form`] (the default): the SSO buttons above the local
//!   username/password form, as before this setting existed.
//! * [`LoginMode::Sso`]: only the SSO button(s); the local form is hidden.
//! * [`LoginMode::SsoRedirect`]: no sign-in page at all; the browser goes
//!   straight to the identity provider.
//!
//! `/login?local` always shows the full page, so a local administrator can
//! still sign in when the identity provider is down or misconfigured.
//!
//! # Scope
//!
//! * **Display only.** The setting decides what the sign-in page shows. It
//!   does not decide who may sign in: the login endpoint enforces the local
//!   login policy on its own (`ALLOW_LOCAL_ADMIN_LOGIN`,
//!   `SSO_DISABLE_ADMIN_BREAK_GLASS`; see `api::handlers::auth`).
//! * **Fail open.** No row, an unreadable row or an unknown value all read as
//!   [`LoginMode::Form`], and the web UI falls back to the form whenever no
//!   SSO provider is enabled. A broken setting must never lock everyone out.
//!
//! Stored in the key/value `system_settings` table, edited through
//! `PATCH /api/v1/admin/settings/system` and published to every caller
//! (anonymous included) by `GET /api/v1/system/config` as `ui.login_page`.

use arsenal_store::StorePool;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// The `system_settings` key the stored value lives under.
pub const LOGIN_PAGE_SETTING_KEY: &str = "ui.login_page";

/// Upper bound on the length of a provider id, in bytes.
pub const MAX_PROVIDER_ID_LEN: usize = 128;

/// What `/login` shows when an SSO provider is enabled.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoginMode {
    /// SSO buttons and the local username/password form.
    #[default]
    Form,
    /// Only the SSO button(s).
    Sso,
    /// Straight to the identity provider, without a sign-in page.
    SsoRedirect,
}

/// The sign-in page setting.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LoginPageSettings {
    /// What `/login` shows when an SSO provider is enabled.
    #[serde(default)]
    pub mode: LoginMode,
    /// The provider `sso_redirect` sends the browser to, by id (as listed by
    /// `GET /api/v1/auth/sso/providers`). Unset, the only enabled OIDC or
    /// SAML provider is used; with several and none chosen, the page shows
    /// their buttons instead of redirecting.
    #[serde(default)]
    pub sso_provider: Option<String>,
}

impl LoginPageSettings {
    /// Check and canonicalise a value sent by an admin: the provider id is
    /// trimmed, an empty id means "none", and an id longer than
    /// [`MAX_PROVIDER_ID_LEN`] or with characters outside ASCII letters,
    /// digits, `-`, `_` and `.` is refused.
    pub fn normalize(self) -> Result<Self, String> {
        let sso_provider = match self.sso_provider.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(id) if id.len() > MAX_PROVIDER_ID_LEN => {
                return Err(format!(
                    "login_page.sso_provider must be at most {MAX_PROVIDER_ID_LEN} characters"
                ));
            }
            Some(id)
                if !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) =>
            {
                return Err(format!(
                    "login_page.sso_provider {id:?} may only contain letters, digits, '-', '_' and '.'"
                ));
            }
            Some(id) => Some(id.to_string()),
        };
        Ok(Self {
            mode: self.mode,
            sso_provider,
        })
    }
}

/// Decode a stored value; anything unreadable is the default (see the module
/// docs on failing open).
pub fn decode(value: Option<&serde_json::Value>) -> LoginPageSettings {
    let Some(value) = value else {
        return LoginPageSettings::default();
    };
    // serde also reads a struct from a JSON array; only an object is valid.
    if !value.is_object() {
        tracing::warn!(
            key = LOGIN_PAGE_SETTING_KEY,
            "stored sign-in page setting is not an object; showing the sign-in form"
        );
        return LoginPageSettings::default();
    }
    match serde_json::from_value::<LoginPageSettings>(value.clone()) {
        Ok(settings) => settings,
        Err(e) => {
            tracing::warn!(
                key = LOGIN_PAGE_SETTING_KEY,
                error = %e,
                "stored sign-in page setting is unreadable; showing the sign-in form"
            );
            LoginPageSettings::default()
        }
    }
}

/// Read the stored setting. A database error is returned to the caller,
/// which decides whether to fail open (`/system/config`) or report it.
pub async fn try_load(db: &StorePool) -> Result<LoginPageSettings, arsenal_store::Error> {
    let value: Option<serde_json::Value> =
        arsenal_store::query_scalar("SELECT value FROM system_settings WHERE key = $1")
            .bind(LOGIN_PAGE_SETTING_KEY)
            .fetch_optional(db)
            .await?;
    Ok(decode(value.as_ref()))
}

/// Read the stored setting, treating a database error as the default.
pub async fn load_or_default(db: &StorePool) -> LoginPageSettings {
    match try_load(db).await {
        Ok(settings) => settings,
        Err(e) => {
            tracing::warn!(error = %e, "failed to read the sign-in page setting; showing the sign-in form");
            LoginPageSettings::default()
        }
    }
}

/// Persist an already [`LoginPageSettings::normalize`]d value.
pub async fn store(
    db: &StorePool,
    settings: &LoginPageSettings,
    updated_by: Uuid,
) -> Result<(), arsenal_store::Error> {
    arsenal_store::query(
        r#"
        INSERT INTO system_settings (key, value, description, updated_by)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (key) DO UPDATE
            SET value = $2, updated_by = $4, updated_at = NOW()
        "#,
    )
    .bind(LOGIN_PAGE_SETTING_KEY)
    .bind(serde_json::json!(settings))
    .bind("How the web UI sign-in page offers SSO (display only, not access control)")
    .bind(updated_by)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(ak_test_shard = "services-1")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_each_mode_and_fails_open() {
        assert_eq!(decode(None), LoginPageSettings::default());
        assert_eq!(decode(None).mode, LoginMode::Form);
        let redirect = decode(Some(
            &json!({"mode": "sso_redirect", "sso_provider": "abc"}),
        ));
        assert_eq!(redirect.mode, LoginMode::SsoRedirect);
        assert_eq!(redirect.sso_provider.as_deref(), Some("abc"));
        assert_eq!(decode(Some(&json!({"mode": "sso"}))).mode, LoginMode::Sso);
        // Unknown mode, unknown field or the wrong shape: the form.
        for bad in [
            json!({"mode": "magic"}),
            json!({"mode": "sso", "extra": 1}),
            json!(["sso"]),
            json!("sso"),
        ] {
            assert_eq!(decode(Some(&bad)), LoginPageSettings::default(), "{bad}");
        }
    }

    #[test]
    fn serializes_modes_in_snake_case() {
        let value = serde_json::to_value(LoginPageSettings {
            mode: LoginMode::SsoRedirect,
            sso_provider: None,
        })
        .unwrap();
        assert_eq!(value, json!({"mode": "sso_redirect", "sso_provider": null}));
    }

    #[test]
    fn normalize_trims_and_checks_the_provider_id() {
        let with = |id: &str| LoginPageSettings {
            mode: LoginMode::SsoRedirect,
            sso_provider: Some(id.to_string()),
        };
        assert_eq!(
            with("  0b6f2c1e-0a9d-4e8b-9a51-3c2d1e0f9a7b ")
                .normalize()
                .unwrap()
                .sso_provider
                .as_deref(),
            Some("0b6f2c1e-0a9d-4e8b-9a51-3c2d1e0f9a7b")
        );
        assert_eq!(with("   ").normalize().unwrap().sso_provider, None);
        assert!(with("a b").normalize().is_err());
        assert!(with("x/../y").normalize().is_err());
        assert!(with(&"a".repeat(MAX_PROVIDER_ID_LEN + 1))
            .normalize()
            .is_err());
        assert_eq!(
            with("ok").normalize().unwrap().mode,
            LoginMode::SsoRedirect,
            "the mode is kept"
        );
    }
}
