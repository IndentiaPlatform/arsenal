//! v2 and v3 repository API (PLAN 2.8; REQ-AF-REPOS-025/026, REQ-AF-STORAGE-020).
//!
//! `GET /artifactory/api/v2/repositories/<key>`,
//! `PUT|POST|GET|DELETE /artifactory/api/v2/repositories/batch` and
//! `GET /artifactory/api/v3/repositories[?federated=]`.
//!
//! Every write goes through the v1 handlers in [`super::handlers`], one
//! repository at a time, so the v1 validation, defaults and native side
//! effects apply unchanged.

use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, RawQuery, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};

use super::handlers;
use super::model::RepoView;
use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Upper bound of the body of one v1 delete report.
const REPORT_CAP: usize = 64 * 1024;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/artifactory/api/v2/repositories/batch",
            get(batch_get)
                .put(batch_create)
                .post(batch_update)
                .delete(batch_delete),
        )
        .route("/artifactory/api/v2/repositories/{key}", get(get_one))
        .route("/artifactory/api/v3/repositories", get(list_v3))
}

/// The v2 form of a v1 config document: `type` is the lower-case class.
pub fn v2_doc(mut doc: Value) -> Value {
    if let Value::Object(m) = &mut doc {
        let class = m
            .get("rclass")
            .and_then(Value::as_str)
            .unwrap_or("local")
            .to_ascii_lowercase();
        m.insert("type".into(), json!(class));
    }
    doc
}

/// One entry of `GET api/v3/repositories`.
pub fn v3_entry(view: &RepoView, artifactory_base: &str) -> Value {
    let mut entry = view.list_entry(artifactory_base);
    if let Value::Object(m) = &mut entry {
        m.insert("type".into(), json!(view.rclass.list_type()));
        m.insert("federated".into(), json!(view.is_federated()));
    }
    entry
}

/// The `?federated=` filter: `None` keeps everything.
pub fn parse_federated(query: Option<&str>) -> ApiResult<Option<bool>> {
    match query_values(query, "federated").first().map(String::as_str) {
        None => Ok(None),
        Some(v) if v.eq_ignore_ascii_case("true") => Ok(Some(true)),
        Some(v) if v.eq_ignore_ascii_case("false") => Ok(Some(false)),
        Some(v) => Err(ArtifactoryError::bad_request(format!(
            "Invalid value for 'federated': {v}"
        ))),
    }
}

/// Every value of a (possibly repeated) query parameter, URL-decoded.
pub fn query_values(query: Option<&str>, name: &str) -> Vec<String> {
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .filter(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty())
        .collect()
}

/// The configs of a batch create/update body: a JSON array of objects, each
/// with a string `key`.
pub fn parse_batch_configs(body: &[u8]) -> ApiResult<Vec<(String, Map<String, Value>)>> {
    let items = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Array(items)) => items,
        Ok(_) => {
            return Err(ArtifactoryError::bad_request(
                "The request body must be a JSON array of repository configurations",
            ))
        }
        Err(e) => {
            return Err(ArtifactoryError::bad_request(format!(
                "Malformed JSON: {e}"
            )))
        }
    };
    items
        .into_iter()
        .map(|item| match item {
            Value::Object(m) => match m.get("key").and_then(Value::as_str) {
                Some(k) if !k.is_empty() => Ok((k.to_string(), m)),
                _ => Err(ArtifactoryError::bad_request(
                    "Every repository configuration needs a 'key'",
                )),
            },
            _ => Err(ArtifactoryError::bad_request(
                "Every repository configuration must be a JSON object",
            )),
        })
        .collect()
}

/// The keys of a batch delete body: a JSON array of strings.
pub fn parse_batch_keys(body: &[u8]) -> ApiResult<Vec<String>> {
    let parsed: Value = serde_json::from_slice(body)
        .map_err(|e| ArtifactoryError::bad_request(format!("Malformed JSON: {e}")))?;
    let Value::Array(items) = parsed else {
        return Err(ArtifactoryError::bad_request(
            "The request body must be a JSON array of repository keys",
        ));
    };
    items
        .into_iter()
        .map(|v| match v {
            Value::String(s) if !s.is_empty() => Ok(s),
            _ => Err(ArtifactoryError::bad_request(
                "Every repository key must be a non-empty string",
            )),
        })
        .collect()
}

/// `GET api/v2/repositories/<key>` (REQ-AF-REPOS-026).
pub async fn get_one(
    State(state): State<SharedState>,
    user: CompatUser,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    let Json(doc) = handlers::get_one(State(state), user, Path(key.clone()))
        .await
        .map_err(|e| crate::compat::later::repo_rules::v2_missing(e, &key))?; // H27b
    Ok(Json(v2_doc(doc)))
}

/// `GET api/v2/repositories/batch?names=a&names=b`: object keyed by repo
/// key; keys the caller cannot see are left out.
pub async fn batch_get(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    let mut out = Map::new();
    for key in query_values(query.as_deref(), "names") {
        match handlers::get_one(
            State(state.clone()),
            CompatUser(user.clone()),
            Path(key.clone()),
        )
        .await
        .map_err(|e| crate::compat::later::repo_rules::v2_missing(e, &key)) // H27b
        {
            Ok(Json(doc)) => {
                out.insert(key, v2_doc(doc));
            }
            Err(e) if e.status == StatusCode::NOT_FOUND => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Json(Value::Object(out)))
}

/// `PUT api/v2/repositories/batch` (REQ-AF-REPOS-025): create each config,
/// `201` once all are created; the first failure ends the batch.
pub async fn batch_create(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let configs = parse_batch_configs(&body)?;
    for (key, config) in configs {
        handlers::create(
            State(state.clone()),
            CompatAdmin(auth.clone()),
            Path(key),
            OriginalUri(uri.clone()),
            json_headers(&headers),
            Bytes::from(Value::Object(config).to_string()),
        )
        .await?;
    }
    Ok(StatusCode::CREATED.into_response())
}

/// `POST api/v2/repositories/batch` (REQ-AF-REPOS-025): partial update of
/// each config.
pub async fn batch_update(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let configs = parse_batch_configs(&body)?;
    for (key, config) in configs {
        handlers::update(
            State(state.clone()),
            CompatAdmin(auth.clone()),
            Path(key),
            OriginalUri(uri.clone()),
            json_headers(&headers),
            Bytes::from(Value::Object(config).to_string()),
        )
        .await?;
    }
    Ok(StatusCode::OK.into_response())
}

/// `DELETE api/v2/repositories/batch` (REQ-AF-REPOS-025): one v1 delete
/// report per key (unknown keys included), `200`.
pub async fn batch_delete(
    State(state): State<SharedState>,
    CompatAdmin(auth): CompatAdmin,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let keys = parse_batch_keys(&body)?;
    let mut reports = Vec::with_capacity(keys.len());
    for key in keys {
        let report = match handlers::delete(
            State(state.clone()),
            CompatAdmin(auth.clone()),
            Path(key.clone()),
        )
        .await
        {
            Ok(resp) => response_json(resp).await,
            Err(e) => failed_report(&key, &e),
        };
        reports.push(report);
    }
    Ok(Json(json!({ "reports": reports })))
}

fn failed_report(key: &str, e: &ArtifactoryError) -> Value {
    let message = e
        .body()
        .pointer("/errors/0/message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    json!({
        "repoKey": key,
        "statusMsg": message,
        "deletedArtifactsCount": 0,
        "success": false,
    })
}

/// A v1 delete report is a small JSON object; the read is bounded.
#[allow(clippy::disallowed_methods)]
async fn response_json(resp: Response) -> Value {
    // STREAMING-EXEMPT: a small v1 delete report, capped at REPORT_CAP
    axum::body::to_bytes(resp.into_body(), REPORT_CAP)
        .await
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

/// The request headers with a JSON content type, as the v1 handlers demand
/// one even when a client sent the batch without it.
fn json_headers(headers: &HeaderMap) -> HeaderMap {
    let mut h = headers.clone();
    h.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    h
}

/// `GET api/v3/repositories[?federated=true|false]` (REQ-AF-STORAGE-020).
pub async fn list_v3(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    let federated = parse_federated(query.as_deref())?;
    let base = handlers::artifactory_base(&headers, &uri);
    let entries: Vec<Value> = handlers::all_views(&state, &user)
        .await?
        .iter()
        .filter(|v| federated.is_none_or(|f| v.is_federated() == f))
        .map(|v| v3_entry(v, &base))
        .collect();
    Ok(Json(Value::Array(entries)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::repos::model::{PackageType, RClass};

    fn view(rclass: RClass, config: Value) -> RepoView {
        RepoView {
            key: "k".into(),
            rclass,
            package_type: PackageType::parse("generic").unwrap(),
            description: None,
            url: None,
            username: None,
            has_password: false,
            members: vec![],
            config: serde_json::from_value(config).unwrap(),
        }
    }

    #[test]
    fn v2_type_is_lower_case_class() {
        let d = v2_doc(json!({"key": "a", "rclass": "Remote"}));
        assert_eq!(d["type"], "remote");
        assert_eq!(v2_doc(json!({}))["type"], "local");
        assert_eq!(v2_doc(json!(1)), json!(1));
    }

    #[test]
    fn v3_entries_carry_type_and_federated_flag() {
        let e = v3_entry(&view(RClass::Local, json!({})), "http://h/artifactory");
        assert_eq!(e["type"], "LOCAL");
        assert_eq!(e["federated"], false);
        assert_eq!(e["url"], "http://h/artifactory/k");
        assert!(e.get("packageType").is_some());
        let f = v3_entry(
            &view(RClass::Local, json!({"members": [{"url": "x"}]})),
            "http://h/artifactory",
        );
        assert_eq!(f["type"], "LOCAL");
        assert_eq!(f["federated"], true);
        let r = v3_entry(&view(RClass::Virtual, json!({})), "b");
        assert_eq!(r["type"], "VIRTUAL");
    }

    #[test]
    fn federated_filter() {
        assert_eq!(parse_federated(None).unwrap(), None);
        assert_eq!(parse_federated(Some("federated=true")).unwrap(), Some(true));
        assert_eq!(
            parse_federated(Some("federated=FALSE")).unwrap(),
            Some(false)
        );
        assert!(parse_federated(Some("federated=maybe")).is_err());
    }

    #[test]
    fn repeated_query_values() {
        assert_eq!(
            query_values(Some("names=a&x=1&names=b%2Dc&names="), "names"),
            ["a", "b-c"]
        );
        assert!(query_values(None, "names").is_empty());
    }

    #[test]
    fn batch_config_parsing() {
        let ok = parse_batch_configs(br#"[{"key":"a","rclass":"local"},{"key":"b"}]"#).unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[1].0, "b");
        assert!(parse_batch_configs(b"{}").is_err());
        assert!(parse_batch_configs(b"nope").is_err());
        assert!(parse_batch_configs(br#"[{"rclass":"local"}]"#).is_err());
        assert!(parse_batch_configs(b"[1]").is_err());
    }

    #[test]
    fn batch_key_parsing() {
        assert_eq!(parse_batch_keys(br#"["a","b"]"#).unwrap(), ["a", "b"]);
        assert!(parse_batch_keys(br#"["a",1]"#).is_err());
        assert!(parse_batch_keys(br#"{"a":1}"#).is_err());
        assert!(parse_batch_keys(b"x").is_err());
    }

    #[test]
    fn failed_reports_name_the_key() {
        let r = failed_report("k", &ArtifactoryError::bad_request("boom"));
        assert_eq!(r["repoKey"], "k");
        assert_eq!(r["success"], false);
        assert_eq!(r["statusMsg"], "boom");
    }

    #[tokio::test]
    async fn report_bodies_are_read_back() {
        let resp = Json(json!({"repoKey": "a", "success": true})).into_response();
        assert_eq!(response_json(resp).await["success"], true);
        let h = json_headers(&HeaderMap::new());
        assert_eq!(h[axum::http::header::CONTENT_TYPE], "application/json");
    }
}
