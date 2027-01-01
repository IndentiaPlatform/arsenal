//! The Access Platform Auditor role (PLAN-rest R.1, REQ-LATER-MISC-038).
//!
//! - `platform_auditor` on the v2 user body: stored in
//!   `compat_lt_platform_auditors`, shown on the user document, refused
//!   together with `admin` ([`check_body`], [`apply`], [`decorate`]).
//! - [`middleware`] (inside the compat auth layer): an auditor's `GET` of
//!   projects, v2 users, groups and permissions runs as an instance-wide
//!   admin when the credential is full-scope; a repository-restricted or
//!   down-scoped token keeps its restriction. A write there reaches the
//!   handler with the caller unchanged; when the handler refuses it, an
//!   auditor gets the original's `403 Forbidden` body. Every other route sees
//!   the caller unchanged (so `/access/api/v1/roles` stays `403`).

use arsenal_store::StorePool;
use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::access_rules::{auditor_conflict, auditor_may};
use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatPrincipal;
use crate::compat::error::AccessError;
use crate::models::access_scope::AccessScope;

const FIELD: &str = "platform_auditor";

fn db_err(e: arsenal_store::Error) -> AccessError {
    crate::error::AppError::Database(e.to_string()).into()
}

/// The `platform_auditor` of a body (`None` when absent or not a boolean).
pub fn requested(body: &Map<String, Value>) -> Option<bool> {
    body.get(FIELD).and_then(Value::as_bool)
}

/// `400` for a body asking for both `admin` and `platform_auditor`.
pub fn check_body(body: &Map<String, Value>) -> Result<(), AccessError> {
    let admin = body.get("admin").and_then(Value::as_bool).unwrap_or(false);
    match auditor_conflict(admin, requested(body).unwrap_or(false)) {
        Some(m) => Err(AccessError::new(StatusCode::BAD_REQUEST, m)),
        None => Ok(()),
    }
}

pub async fn is_auditor(db: &StorePool, user_id: Uuid) -> Result<bool, AccessError> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_lt_platform_auditors WHERE user_id = $1)",
    )
    .bind(user_id)
    .fetch_one(db)
    .await
    .map_err(db_err)
}

/// Store the body's `platform_auditor` (if it names one) for user `name`.
pub async fn apply(
    state: &SharedState,
    name: &str,
    body: &Map<String, Value>,
) -> Result<(), AccessError> {
    let Some(on) = requested(body) else {
        return Ok(());
    };
    let sql = if on {
        "INSERT INTO compat_lt_platform_auditors (user_id) \
         SELECT id FROM users WHERE username = $1 ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM compat_lt_platform_auditors \
         WHERE user_id = (SELECT id FROM users WHERE username = $1)"
    };
    arsenal_store::query(sql)
        .bind(name)
        .execute(&state.db)
        .await
        .map_err(db_err)?;
    Ok(())
}

/// Add `platform_auditor` to an Access v2 user document.
pub async fn decorate(
    state: &SharedState,
    user_id: Uuid,
    doc: &mut Value,
) -> Result<(), AccessError> {
    if let Value::Object(map) = doc {
        map.insert(FIELD.into(), json!(is_auditor(&state.db, user_id).await?));
    }
    Ok(())
}

/// The view an auditor credential reads the governed APIs with: an
/// instance-wide admin, but only when the credential itself is full-scope
/// (no repository list, no action ceiling below `admin`). A repository-
/// restricted or down-scoped token keeps its own restriction, so the role
/// cannot widen a token beyond what it was minted for.
fn elevated(ext: &AuthExtension) -> Option<AuthExtension> {
    if matches!(ext.allowed_repo_ids, AccessScope::Restricted(_)) || !ext.has_scope("admin") {
        return None;
    }
    let mut ext = ext.clone();
    ext.is_admin = true;
    ext.allowed_repo_ids = AccessScope::Admin;
    Some(ext)
}

/// See the module documentation.
pub async fn middleware(
    State(state): State<SharedState>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(read) = auditor_may(request.method(), request.uri().path()) else {
        return next.run(request).await;
    };
    let ext = match request.extensions().get::<CompatPrincipal>() {
        Some(CompatPrincipal::User(ext)) if !ext.is_admin => ext.clone(),
        _ => return next.run(request).await,
    };
    // A write goes to the handler unchanged, which allows what the caller may
    // do on its own (a project admin editing its project, a user editing
    // itself) and refuses the rest; only that refusal's body becomes the
    // original's auditor answer.
    if !read {
        let resp = next.run(request).await;
        if resp.status() != StatusCode::FORBIDDEN {
            return resp;
        }
        return match is_auditor(&state.db, ext.user_id).await {
            Ok(true) => auditor_write_refusal(),
            _ => resp,
        };
    }
    // Reads are elevated only for a full-scope credential.
    let Some(view) = elevated(&ext) else {
        return next.run(request).await;
    };
    match is_auditor(&state.db, ext.user_id).await {
        Ok(true) => {}
        Ok(false) => return next.run(request).await,
        Err(e) => return e.into_response(),
    }
    request.extensions_mut().insert(view.clone());
    request.extensions_mut().insert(CompatPrincipal::User(view));
    next.run(request).await
}

/// The original's answer to an auditor write it refuses.
fn auditor_write_refusal() -> Response {
    AccessError::new(StatusCode::FORBIDDEN, "Forbidden").into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn body_rules() {
        assert_eq!(
            requested(&obj(json!({"platform_auditor": true}))),
            Some(true)
        );
        assert_eq!(requested(&obj(json!({}))), None);
        assert!(check_body(&obj(json!({"platform_auditor": true}))).is_ok());
        assert!(check_body(&obj(json!({"admin": true}))).is_ok());
        assert!(check_body(&obj(json!({"admin": true, "platform_auditor": true}))).is_err());
    }

    fn auditor() -> AuthExtension {
        AuthExtension {
            username: "aud".into(),
            allowed_repo_ids: AccessScope::Admin,
            ..Default::default()
        }
    }

    #[test]
    fn full_scope_token_reads_as_admin() {
        let v = elevated(&auditor()).expect("full-scope token is elevated");
        assert!(v.is_admin);
        assert_eq!(v.allowed_repo_ids, AccessScope::Admin);
        let wildcard = AuthExtension {
            scopes: Some(vec!["*".into()]),
            ..auditor()
        };
        assert!(elevated(&wildcard).is_some());
    }

    /// A repository-restricted or down-scoped auditor token is not widened.
    #[test]
    fn scoped_token_keeps_its_restriction() {
        let repo_scoped = AuthExtension {
            allowed_repo_ids: AccessScope::Restricted(vec![Uuid::new_v4()]),
            ..auditor()
        };
        assert!(elevated(&repo_scoped).is_none());
        let read_only = AuthExtension {
            scopes: Some(vec!["read:artifacts".into()]),
            ..auditor()
        };
        assert!(elevated(&read_only).is_none());
    }
}
