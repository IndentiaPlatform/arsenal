//! Xray webhooks (plan task 1.4; REQ-XRAY-POLICIES-040, 075;
//! REQ-XRAY-DATA-050).
//!
//! CRUD over `compat_xr_webhooks` (migration 1253) for instance admins. The
//! wire rules are [`super::webhook_model`]; the password is encrypted with
//! the native `webhook_secret_crypto` key. [`check_policy_webhooks`] is the
//! policy-side check: a rule's `actions.webhooks` must name stored webhooks,
//! exactly, as soon as their create has answered.

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::xray::audit;
use crate::compat::xray::projects::db_error;
use crate::compat::xray::webhook_model::{
    name_taken, not_found, read_not_found, rule_webhooks, unrecognized, url_taken, validate, View,
    Webhook, WebhookInput,
};
use crate::compat::xray::wire::{info, parse_object, BodyError, XrayAdmin};
use crate::services::webhook_secret_crypto;

type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/webhooks", get(list).post(create))
        .route(
            "/xray/api/v1/webhooks/{name}",
            get(read).put(update).delete(delete),
        )
}

/// The read columns, as a literal so the queries stay static strings.
macro_rules! select {
    () => {
        "SELECT id, name, url, description, headers, user_name,
                password_encrypted IS NOT NULL AS has_password, use_proxy
           FROM compat_xr_webhooks"
    };
}

async fn find(db: &StorePool, name: &str) -> arsenal_store::Result<Option<Webhook>> {
    arsenal_store::query_as(concat!(select!(), " WHERE name = $1"))
        .bind(name)
        .fetch_optional(db)
        .await
}

/// The names of the stored webhooks among `names` (exact match).
async fn existing_names(db: &StorePool, names: &[String]) -> arsenal_store::Result<Vec<String>> {
    arsenal_store::query_scalar("SELECT name FROM compat_xr_webhooks WHERE name = ANY($1)")
        .bind(names)
        .fetch_all(db)
        .await
}

/// Refuses a policy whose rules name a webhook that does not exist.
pub async fn check_policy_webhooks(db: &StorePool, rules: &[Value]) -> XResult<()> {
    let wanted = rule_webhooks(rules);
    if wanted.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = wanted.iter().map(|(_, w)| w.clone()).collect();
    let known = existing_names(db, &names).await.map_err(db_error)?;
    match wanted.iter().find(|(_, w)| !known.contains(w)) {
        Some((r, w)) => Err(unrecognized(r, w)),
        None => Ok(()),
    }
}

fn input(body: &Bytes, path_name: Option<&str>) -> XResult<WebhookInput> {
    validate(&parse_object(body, BodyError::Json)?, path_name)
}

fn encrypted(password: Option<&str>) -> XResult<Option<Vec<u8>>> {
    password
        .map(|p| {
            webhook_secret_crypto::encrypt_secret(p).map_err(|e| {
                tracing::warn!(error = %e, "compat xray webhook password encryption failed");
                XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            })
        })
        .transpose()
}

/// `409` when another webhook (not `except`) already uses the URL.
async fn check_url_free(db: &StorePool, url: &str, except: Option<&str>) -> XResult<()> {
    let taken: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_xr_webhooks
                         WHERE url = $1 AND ($2::text IS NULL OR name <> $2))",
    )
    .bind(url)
    .bind(except)
    .fetch_one(db)
    .await
    .map_err(db_error)?;
    if taken {
        Err(url_taken(url))
    } else {
        Ok(())
    }
}

async fn list(State(state): State<SharedState>, _admin: XrayAdmin) -> Response {
    let run = async {
        let all: Vec<Webhook> = arsenal_store::query_as(concat!(select!(), " ORDER BY name"))
            .fetch_all(&state.db)
            .await
            .map_err(db_error)?;
        let docs = all.iter().map(|w| w.doc(View::List)).collect();
        Ok::<_, XrayError>(Json(Value::Array(docs)).into_response())
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn read(
    State(state): State<SharedState>,
    _admin: XrayAdmin,
    Path(name): Path<String>,
) -> Response {
    match find(&state.db, &name).await {
        Ok(Some(w)) => Json(w.doc(View::Single)).into_response(),
        Ok(None) => read_not_found().into_response(),
        Err(e) => db_error(e).into_response(),
    }
}

async fn create(State(state): State<SharedState>, admin: XrayAdmin, body: Bytes) -> Response {
    let run = async {
        let w = input(&body, None)?;
        if find(&state.db, &w.name).await.map_err(db_error)?.is_some() {
            return Err(name_taken(&w.name));
        }
        check_url_free(&state.db, &w.url, None).await?;
        let password = encrypted(w.password.as_deref())?;
        let inserted = arsenal_store::query(
            "INSERT INTO compat_xr_webhooks
                 (name, url, description, headers, user_name, password_encrypted, use_proxy)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT DO NOTHING",
        )
        .bind(&w.name)
        .bind(&w.url)
        .bind(&w.description)
        .bind(w.headers.clone().map(Value::Object))
        .bind(&w.user_name)
        .bind(password)
        .bind(w.use_proxy)
        .execute(&state.db)
        .await
        .map_err(db_error)?;
        if inserted.rows_affected() == 0 {
            return Err(name_taken(&w.name));
        }
        audit::record(
            &state.db,
            audit::WEBHOOK_CREATED,
            &w.name,
            json!({ "url": w.url }),
            &admin.0.username,
        )
        .await;
        Ok(info(
            StatusCode::CREATED,
            format!("Webhook {} has been successfully created", w.name),
        ))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

/// `PUT` replaces the webhook: fields left out are gone afterwards.
async fn update(
    State(state): State<SharedState>,
    admin: XrayAdmin,
    Path(name): Path<String>,
    body: Bytes,
) -> Response {
    let run = async {
        if find(&state.db, &name).await.map_err(db_error)?.is_none() {
            return Err(not_found(&name));
        }
        let w = input(&body, Some(&name))?;
        check_url_free(&state.db, &w.url, Some(&name)).await?;
        let password = encrypted(w.password.as_deref())?;
        arsenal_store::query(
            "UPDATE compat_xr_webhooks
                SET url = $2, description = $3, headers = $4, user_name = $5,
                    password_encrypted = $6, use_proxy = $7, modified_at = now()
              WHERE name = $1",
        )
        .bind(&name)
        .bind(&w.url)
        .bind(&w.description)
        .bind(w.headers.clone().map(Value::Object))
        .bind(&w.user_name)
        .bind(password)
        .bind(w.use_proxy)
        .execute(&state.db)
        .await
        .map_err(|e| match &e {
            arsenal_store::Error::Database(d) if d.is_unique_violation() => url_taken(&w.url),
            _ => db_error(e),
        })?;
        audit::record(
            &state.db,
            audit::WEBHOOK_UPDATED,
            &name,
            json!({ "url": w.url }),
            &admin.0.username,
        )
        .await;
        Ok(info(
            StatusCode::OK,
            format!("Webhook {name} has been successfully updated"),
        ))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn delete(
    State(state): State<SharedState>,
    admin: XrayAdmin,
    Path(name): Path<String>,
) -> Response {
    let run = async {
        let gone = arsenal_store::query("DELETE FROM compat_xr_webhooks WHERE name = $1")
            .bind(&name)
            .execute(&state.db)
            .await
            .map_err(db_error)?;
        if gone.rows_affected() == 0 {
            return Err(not_found(&name));
        }
        audit::record(
            &state.db,
            audit::WEBHOOK_DELETED,
            &name,
            json!({}),
            &admin.0.username,
        )
        .await;
        Ok(info(
            StatusCode::OK,
            format!("Webhook {name} deleted successfully"),
        ))
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn db() -> Option<StorePool> {
        crate::testing::try_pool_with(2).await
    }

    #[tokio::test]
    async fn policy_check_accepts_known_and_refuses_unknown_names() {
        let Some(db) = db().await else { return };
        let name = format!("wh-test-{}", uuid::Uuid::new_v4().simple());
        arsenal_store::query("INSERT INTO compat_xr_webhooks (name, url) VALUES ($1, $2)")
            .bind(&name)
            .bind(format!("http://127.0.0.1/{name}"))
            .execute(&db)
            .await
            .unwrap();
        let ok = vec![json!({"name":"r1","actions":{"webhooks":[name]}})];
        assert!(check_policy_webhooks(&db, &ok).await.is_ok());
        assert!(
            check_policy_webhooks(&db, &[json!({"name":"r1","actions":{}})])
                .await
                .is_ok()
        );
        let upper = name.to_uppercase();
        let bad = vec![json!({"name":"r1","actions":{"webhooks":[name, upper]}})];
        let e = check_policy_webhooks(&db, &bad).await.unwrap_err();
        assert_eq!(
            e.message,
            format!("Found Invalid Policy: rule r1 triggers an unrecognized webhook {upper}")
        );
        let found = find(&db, &name).await.unwrap().unwrap();
        assert!(!found.has_password);
        assert!(check_url_free(&db, &found.url, Some(&name)).await.is_ok());
        assert_eq!(
            check_url_free(&db, &found.url, None)
                .await
                .unwrap_err()
                .message,
            format!("Webhook with url {} already exists", found.url)
        );
        arsenal_store::query("DELETE FROM compat_xr_webhooks WHERE name = $1")
            .bind(&name)
            .execute(&db)
            .await
            .unwrap();
    }

    #[test]
    fn passwords_are_encrypted_or_absent() {
        assert_eq!(encrypted(None).unwrap(), None);
    }
}
