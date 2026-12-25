//! Native HTTP applications and workers share this one tenant-scoped literal.
use super::{
    db::{literal, sha, ApiResult, Db},
    Identity,
};
use axum::{
    extract::{Extension, Request, State},
    http::{Method, StatusCode as Code},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

const KEY: &str = "registry-mode";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    read_only: bool,
}

fn pattern(db: &Db) -> String {
    let graph = format!("{}registrySettings", db.ns);
    format!("GRAPH <{graph}> {{ <{graph}/{}> a:value", sha(KEY))
}

fn decode(record: &str) -> ApiResult<bool> {
    let value: Value = serde_json::from_str(record).map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    if value["key"] != KEY || !value["version"].is_string() {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    value["data"]["read_only"]
        .as_bool()
        .ok_or(Code::SERVICE_UNAVAILABLE)
}

async fn read(db: &Db) -> ApiResult<(bool, Option<String>)> {
    let mut rows = db
        .select(&format!(
            "SELECT ?v WHERE {{ {} ?v }} }} LIMIT 2",
            pattern(db)
        ))
        .await?;
    if rows.len() > 1 {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    let Some(mut row) = rows.pop() else {
        return Ok((false, None));
    };
    let raw = row.remove("v").ok_or(Code::SERVICE_UNAVAILABLE)?;
    Ok((decode(&raw)?, Some(raw)))
}

pub(super) async fn status(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(
        json!({"read_only": read(&db).await?.0, "multi_node": false}),
    ))
}

pub(super) async fn change(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(change): Json<Change>,
) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let (_, old) = read(&db).await?;
    let value = json!({"key":KEY,"version":uuid::Uuid::new_v4(),"data":{"read_only":change.read_only, "updated_by":user.id}});
    let subject = pattern(&db);
    let add = format!("{subject} {} }}", literal(&value.to_string()));
    let (query, expected) = match old {
        Some(old) => {
            let remove = format!("{subject} {} }}", literal(&old));
            (
                format!("DELETE {{ {remove} }} INSERT {{ {add} }} WHERE {{ {remove} }}"),
                2,
            )
        }
        None => (
            format!("INSERT {{ {add} }} WHERE {{ FILTER NOT EXISTS {{ {subject} ?prior }} }} }}"),
            1,
        ),
    };
    let res = db.post("update", &query).await?;
    if res["success"] != true {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    match res["affected_triples"].as_u64() {
        Some(0) => Err(Code::CONFLICT),
        Some(n) if n == expected => Ok(Json(
            json!({"read_only":change.read_only,"multi_node":false}),
        )),
        _ => Err(Code::SERVICE_UNAVAILABLE),
    }
}

pub(super) async fn guard(State(db): State<Db>, req: Request, next: Next) -> ApiResult<Response> {
    let path = req.uri().path();
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        || (req.method() == Method::PUT && path == "/api/v1/admin/registry-mode")
        || (req.method() == Method::POST
            && matches!(
                path,
                "/api/v1/auth/login"
                    | "/api/v1/auth/logout"
                    | "/api/v1/auth/refresh"
                    | "/api/v1/auth/sso/exchange"
            ))
        || !read(&db).await?.0
    {
        return Ok(next.run(req).await);
    }
    let body = if path.starts_with("/v2/") {
        json!({"errors":[{"code":"DENIED","message":"Registry is read-only"}]})
    } else {
        json!({"code":"REGISTRY_READ_ONLY","error":"Registry is read-only"})
    };
    Ok((Code::FORBIDDEN, Json(body)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_mode_accepts_only_a_versioned_boolean() {
        assert_eq!(
            decode(r#"{"key":"registry-mode","version":"v","data":{"read_only":true}}"#),
            Ok(true)
        );
        for record in [
            r#"{"key":"registry-mode","data":{"read_only":false}}"#,
            r#"{"key":"other","version":"v","data":{"read_only":false}}"#,
            r#"{"key":"registry-mode","version":"v","data":{"read_only":"false"}}"#,
        ] {
            assert_eq!(decode(record), Err(Code::SERVICE_UNAVAILABLE));
        }
    }
}
