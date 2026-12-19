//! Discover upstream models and datasets with an "in arsenal" marker.
use super::index::all_snapshots;
use super::store::list;
use crate::db::{unavailable, ApiResult, Db};
use crate::{json, Code, Extension, Identity, Json, Router, State, Value};
use axum::extract::{Path, Query};
use axum::routing::get;
use std::collections::BTreeSet;

pub(super) fn router() -> Router<Db> {
    Router::new()
        .route("/api/hub/upstreams", get(upstreams))
        .route("/api/hub/discover/models", get(discover_models))
        .route("/api/hub/discover/models/{ns}/{name}", get(discover_model))
        .route("/api/hub/discover/datasets", get(discover_datasets))
        .route(
            "/api/hub/discover/datasets/{ns}/{name}",
            get(discover_dataset),
        )
}

fn upstream() -> String {
    std::env::var("ARSENAL_HUB_UPSTREAM")
        .or_else(|_| std::env::var("HF_ENDPOINT_UPSTREAM"))
        .ok()
        .filter(|s| {
            s.starts_with("https://")
                || s.starts_with("http://127.0.0.1")
                || s.starts_with("http://localhost")
        })
        .unwrap_or_else(|| "https://huggingface.co".into())
        .trim_end_matches('/')
        .to_string()
}

fn client() -> ApiResult<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("arsenal-hub/1.0")
        .build()
        .map_err(unavailable)
}

async fn upstream_json(url: reqwest::Url) -> ApiResult<Value> {
    let response = client()?
        .get(url)
        .send()
        .await
        .map_err(|_| Code::BAD_GATEWAY)?;
    if !response.status().is_success() {
        return Err(if response.status().as_u16() == 404 {
            Code::NOT_FOUND
        } else {
            Code::BAD_GATEWAY
        });
    }
    response.json().await.map_err(|_| Code::BAD_GATEWAY)
}

async fn upstreams(Extension(_user): Extension<Identity>) -> Json<Value> {
    Json(
        json!([{"id": "huggingface", "name": "Hugging Face", "kind": "huggingface", "endpoint": upstream(), "enabled": true}]),
    )
}

async fn local_models(db: &Db) -> ApiResult<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for s in all_snapshots(db).await? {
        if s["state"] == "released" {
            if let Some(p) = s["path"].as_str() {
                set.insert(p.to_string());
            }
        }
    }
    Ok(set)
}

async fn local_datasets(db: &Db) -> ApiResult<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for (_, s) in list(db, "hubDatasets").await? {
        if let Some(p) = s["path"].as_str() {
            set.insert(p.to_string());
        }
    }
    Ok(set)
}

#[derive(serde::Deserialize, Default)]
struct DiscoverQuery {
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    filter: Option<String>,
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    cursor: Option<String>,
}

fn upstream_url(kind: &str, q: &DiscoverQuery) -> ApiResult<reqwest::Url> {
    let mut url =
        reqwest::Url::parse(&format!("{}/api/{kind}", upstream())).map_err(unavailable)?;
    {
        let mut pairs = url.query_pairs_mut();
        if let Some(s) = q.search.as_deref().filter(|s| !s.trim().is_empty()) {
            pairs.append_pair("search", s.trim());
        }
        if let Some(a) = q.author.as_deref().filter(|s| !s.trim().is_empty()) {
            pairs.append_pair("author", a.trim());
        }
        if let Some(f) = q.filter.as_deref().filter(|s| !s.trim().is_empty()) {
            pairs.append_pair("filter", f.trim());
        }
        let sort = q.sort.as_deref().unwrap_or("downloads");
        if matches!(
            sort,
            "downloads" | "likes" | "lastModified" | "createdAt" | "trendingScore"
        ) {
            pairs.append_pair("sort", sort);
            pairs.append_pair("direction", "-1");
        }
        pairs.append_pair("limit", &q.limit.unwrap_or(24).min(100).to_string());
        pairs.append_pair("full", "true");
        if let Some(c) = q.cursor.as_deref().filter(|s| !s.is_empty()) {
            pairs.append_pair("cursor", c);
        }
    }
    Ok(url)
}

fn mark_state(mut item: Value, local: &BTreeSet<String>) -> Value {
    let id = item["id"]
        .as_str()
        .or_else(|| item["modelId"].as_str())
        .unwrap_or_default();
    let present = local.contains(id);
    item["in_arsenal"] = json!(present);
    item["partially_in_arsenal"] = json!(false);
    item["arsenal_state"] = json!(if present {
        "in_arsenal"
    } else {
        "not_in_arsenal"
    });
    item
}

async fn discover_models(
    State(db): State<Db>,
    Extension(_user): Extension<Identity>,
    Query(q): Query<DiscoverQuery>,
) -> ApiResult<Json<Value>> {
    let local = local_models(&db).await?;
    let url = upstream_url("models", &q)?;
    let data = upstream_json(url).await?;
    let items = data
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|v| mark_state(v, &local))
        .collect::<Vec<_>>();
    Ok(Json(json!({"items": items, "next_cursor": null})))
}

async fn discover_model(
    State(db): State<Db>,
    Extension(_user): Extension<Identity>,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let local = local_models(&db).await?;
    let url = reqwest::Url::parse(&format!("{}/api/models/{ns}/{name}?full=true", upstream()))
        .map_err(unavailable)?;
    let data = upstream_json(url).await?;
    let mut out = mark_state(data, &local);
    out["repo_type"] = json!("model");
    Ok(Json(out))
}

async fn discover_datasets(
    State(db): State<Db>,
    Extension(_user): Extension<Identity>,
    Query(q): Query<DiscoverQuery>,
) -> ApiResult<Json<Value>> {
    let local = local_datasets(&db).await?;
    let url = upstream_url("datasets", &q)?;
    let data = upstream_json(url).await?;
    let items = data
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|v| mark_state(v, &local))
        .collect::<Vec<_>>();
    Ok(Json(json!({"items": items, "next_cursor": null})))
}

async fn discover_dataset(
    State(db): State<Db>,
    Extension(_user): Extension<Identity>,
    Path((ns, name)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let local = local_datasets(&db).await?;
    let url = reqwest::Url::parse(&format!(
        "{}/api/datasets/{ns}/{name}?full=true",
        upstream()
    ))
    .map_err(unavailable)?;
    let data = upstream_json(url).await?;
    let mut out = mark_state(data, &local);
    out["repo_type"] = json!("dataset");
    Ok(Json(out))
}
