//! Plan task 7.4 (REQ-ACCESS-055, 056): AWS IAM role mapping and the vault
//! connector list.
//!
//! - `PUT /access/api/v1/aws/iam_role` (`{"username","iam_role"}`): maps a
//!   native user to an IAM role ARN (`compat_ax_iam_roles`, one per user,
//!   replaced on a second `PUT`). Unknown user `404`, a body without both
//!   fields or a role that is not an IAM role ARN `400`.
//! - `GET /access/api/v1/aws/iam_role/<u>`: `{"username","iam_role"}`, `404`
//!   when the user is unknown or unmapped.
//! - `DELETE /access/api/v1/aws/iam_role/<u>`: `204`, `404` when unmapped.
//! - `GET /access/api/v1/vault/configs`: the fork has no vault connector, so
//!   the list is always `[]`.
//!
//! All routes are admin only.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, put},
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::AccessError;

use super::common::require_admin;

const IAM: &str = "/access/api/v1/aws/iam_role";

/// The routes of plan task 7.4.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(IAM, put(put_role))
        .route(
            &format!("{IAM}/{{username}}"),
            get(get_role).delete(delete_role),
        )
        .route("/access/api/v1/vault/configs", get(vault_configs))
}

fn internal(e: impl std::fmt::Display) -> AccessError {
    AccessError::internal(e)
}

fn bad_request(message: &str) -> AccessError {
    AccessError::new(StatusCode::BAD_REQUEST, message)
}

fn no_mapping(name: &str) -> AccessError {
    AccessError::new(
        StatusCode::NOT_FOUND,
        format!("No IAM role mapping found for user '{name}'"),
    )
}

/// Whether `arn` names an IAM role: `arn:<partition>:iam::<account>:role/<path>`
/// with a 12-digit account and a non-empty role name.
pub fn is_iam_role_arn(arn: &str) -> bool {
    let parts: Vec<&str> = arn.splitn(6, ':').collect();
    let [prefix, partition, service, region, account, resource] = parts[..] else {
        return false;
    };
    prefix == "arn"
        && partition.starts_with("aws")
        && service == "iam"
        && region.is_empty()
        && account.len() == 12
        && account.bytes().all(|b| b.is_ascii_digit())
        && resource
            .strip_prefix("role/")
            .is_some_and(|name| !name.is_empty() && !name.ends_with('/'))
        && !arn.chars().any(char::is_whitespace)
}

/// Parse a `PUT` body into `(username, iam_role)`.
pub fn parse_mapping(body: &[u8]) -> Result<(String, String), AccessError> {
    let v: Value = serde_json::from_slice(body).map_err(|_| bad_request("Malformed JSON body"))?;
    let field = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let username = field("username").ok_or_else(|| bad_request("'username' is required"))?;
    let role = field("iam_role").ok_or_else(|| bad_request("'iam_role' is required"))?;
    if !is_iam_role_arn(&role) {
        return Err(bad_request("'iam_role' must be an AWS IAM role ARN"));
    }
    Ok((username, role))
}

async fn user_id(state: &SharedState, name: &str) -> Result<Option<(Uuid, String)>, AccessError> {
    arsenal_store::query_as::<_, (Uuid, String)>(
        "SELECT id, username FROM users WHERE lower(username) = lower($1) \
         ORDER BY (username = $1) DESC LIMIT 1",
    )
    .bind(name)
    .fetch_optional(&state.db)
    .await
    .map_err(internal)
}

fn doc(username: &str, role: &str) -> Value {
    json!({ "username": username, "iam_role": role })
}

async fn put_role(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    body: Bytes,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    let (name, role) = parse_mapping(&body)?;
    let (id, username) = user_id(&state, &name).await?.ok_or_else(|| {
        AccessError::new(StatusCode::NOT_FOUND, format!("User '{name}' not found"))
    })?;
    arsenal_store::query(
        "INSERT INTO compat_ax_iam_roles (user_id, iam_role) VALUES ($1, $2) \
         ON CONFLICT (user_id) DO UPDATE SET iam_role = $2, updated_at = now()",
    )
    .bind(id)
    .bind(&role)
    .execute(&state.db)
    .await
    .map_err(internal)?;
    Ok(Json(doc(&username, &role)))
}

async fn get_role(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(name): Path<String>,
) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    let (id, username) = user_id(&state, &name)
        .await?
        .ok_or_else(|| no_mapping(&name))?;
    let role = arsenal_store::query_scalar::<_, String>(
        "SELECT iam_role FROM compat_ax_iam_roles WHERE user_id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await
    .map_err(internal)?
    .ok_or_else(|| no_mapping(&name))?;
    Ok(Json(doc(&username, &role)))
}

async fn delete_role(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(name): Path<String>,
) -> Result<StatusCode, AccessError> {
    require_admin(&user)?;
    let (id, _) = user_id(&state, &name)
        .await?
        .ok_or_else(|| no_mapping(&name))?;
    let gone = arsenal_store::query("DELETE FROM compat_ax_iam_roles WHERE user_id = $1")
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(internal)?
        .rows_affected();
    if gone == 0 {
        return Err(no_mapping(&name));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn vault_configs(CompatUser(user): CompatUser) -> Result<Json<Value>, AccessError> {
    require_admin(&user)?;
    Ok(Json(json!([])))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const ARN: &str = "arn:aws:iam::123456789012:role/conformance";

    #[test]
    fn iam_role_arns_are_recognised() {
        for ok in [
            ARN,
            "arn:aws:iam::123456789012:role/path/to/r",
            "arn:aws-us-gov:iam::123456789012:role/r",
        ] {
            assert!(is_iam_role_arn(ok), "{ok}");
        }
        for bad in [
            "",
            "role/x",
            "arn:aws:iam::123456789012:user/x",
            "arn:aws:s3::123456789012:role/x",
            "arn:aws:iam:eu-west-1:123456789012:role/x",
            "arn:aws:iam::12345:role/x",
            "arn:aws:iam::12345678901a:role/x",
            "arn:aws:iam::123456789012:role/",
            "arn:aws:iam::123456789012:role/a b",
            "arn:gcp:iam::123456789012:role/x",
        ] {
            assert!(!is_iam_role_arn(bad), "{bad}");
        }
    }

    #[test]
    fn mapping_body_needs_username_and_a_role_arn() {
        let body = json!({"username": " alice ", "iam_role": ARN}).to_string();
        assert_eq!(
            parse_mapping(body.as_bytes()).unwrap(),
            ("alice".to_owned(), ARN.to_owned())
        );
        for bad in [
            "not json".to_owned(),
            json!({"iam_role": ARN}).to_string(),
            json!({"username": "", "iam_role": ARN}).to_string(),
            json!({"username": "a"}).to_string(),
            json!({"username": "a", "iam_role": 5}).to_string(),
            json!({"username": "a", "iam_role": "nope"}).to_string(),
        ] {
            let err = parse_mapping(bad.as_bytes()).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn mapping_document_and_missing_mapping() {
        assert_eq!(doc("a", ARN), json!({"username": "a", "iam_role": ARN}));
        let e = no_mapping("a");
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(e.body()["errors"][0]["code"], "NOT_FOUND");
    }
}
