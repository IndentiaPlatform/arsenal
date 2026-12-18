//! Read a verified snapshot for the installation tenant. Mounted only under
//! require_instance_admin. The server owns the graph name and query templates.
use std::{collections::BTreeMap, time::Duration};

use axum::{
    extract::{Path, Query},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    api::{validation::validate_outbound_internal_url, SharedState},
    config::secret_or_env,
    error::{AppError, Result},
    services::http_client::{internal_service_client_builder, read_body_capped},
};

pub fn router() -> Router<SharedState> {
    Router::new().route("/{revision}/{report}", get(report))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    issue: Option<String>,
}

fn invalid() -> AppError {
    AppError::Validation("Invalid supply chain report, revision or issue".into())
}
fn unavailable() -> AppError {
    AppError::ServiceUnavailable("IndentiaDB graph is not configured".into())
}
fn failed() -> AppError {
    AppError::BadGateway("IndentiaDB graph query failed".into())
}

fn template(kind: &str, graph: &str, issue: Option<&str>) -> Result<String> {
    let source = match kind {
        "applications" => include_str!("applications.rq"),
        "licenses" if issue.is_none() => include_str!("licenses.rq"),
        "rejected" if issue.is_none() => include_str!("rejected.rq"),
        "rebuilds" => include_str!("rebuilds.rq"),
        "suppliers" => include_str!("suppliers.rq"),
        _ => return Err(invalid()),
    };
    let filter = match issue {
        Some(id)
            if !id.is_empty()
                && id.len() <= 256
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.:/".contains(&c)) =>
        {
            format!("FILTER (?issue = \"{id}\")")
        }
        Some(_) => return Err(invalid()),
        None => String::new(),
    };
    Ok(source.replace("$graph", graph).replace("$filter", &filter))
}

#[derive(Deserialize)]
struct Cell {
    value: String,
}
#[derive(Deserialize)]
struct Bindings {
    bindings: Vec<BTreeMap<String, Cell>>,
}
#[derive(Deserialize)]
struct Response {
    results: Bindings,
}

type Row = BTreeMap<String, String>;

struct Reader {
    url: String,
    token: String,
    client: reqwest::Client,
}

impl Reader {
    fn configured() -> Result<Self> {
        let url = std::env::var("INDENTIADB_URL").map_err(|_| unavailable())?;
        let endpoint = reqwest::Url::parse(&url).map_err(|_| unavailable())?;
        if endpoint.scheme() != "https"
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(unavailable());
        }
        validate_outbound_internal_url(&url, "IndentiaDB").map_err(|_| unavailable())?;
        Ok(Self {
            url: format!("{}/sparql", endpoint.as_str().trim_end_matches('/')),
            token: secret_or_env("INDENTIADB_TOKEN")
                .map_err(|_| unavailable())?
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(unavailable)?,
            client: internal_service_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(|_| unavailable())?,
        })
    }

    async fn select(&self, query: &str) -> Result<Vec<Row>> {
        let response = self
            .client
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("Content-Type", "application/sparql-query")
            .header("Accept", "application/sparql-results+json")
            .body(format!(
                "PREFIX a: <https://id.indentia.ai/arsenal/_/v1/>\n{query}"
            ))
            .send()
            .await
            .map_err(|_| failed())?
            .error_for_status()
            .map_err(|_| failed())?;
        let bytes = read_body_capped(response, 8 * 1024 * 1024)
            .await
            .map_err(|_| failed())?;
        let response: Response = serde_json::from_slice(&bytes).map_err(|_| failed())?;
        Ok(response
            .results
            .bindings
            .into_iter()
            .map(|r| r.into_iter().map(|(key, cell)| (key, cell.value)).collect())
            .collect())
    }
}

mod tenant;

async fn report(
    Path((revision, kind)): Path<(String, String)>,
    Query(params): Query<Options>,
) -> Result<Json<Value>> {
    if revision.len() != 64
        || !revision
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(invalid());
    }
    let tenant = std::env::var("ARSENAL_TENANT").map_err(|_| unavailable())?;
    let ns = tenant::namespace(&tenant).ok_or_else(unavailable)?;
    let graph = format!("<{ns}graph/{revision}>");
    let query = template(&kind, &graph, params.issue.as_deref())?;
    let reader = Reader::configured()?;
    let stamps = reader.select(&format!(
        "SELECT ?time WHERE {{ GRAPH <{ns}snapshots> {{ {graph} a:revision \"{revision}\" }} GRAPH {graph} {{ ?snapshot a:capturedAt ?time }} }}"
    )).await?;
    let time = stamps
        .first()
        .and_then(|row| row.get("time"))
        .ok_or_else(|| AppError::NotFound("Supply chain snapshot not found".into()))?;
    let mut rows = reader.select(&query).await?;
    rows.sort();
    let results = if kind == "suppliers" {
        let mut groups: BTreeMap<String, Vec<Row>> = BTreeMap::new();
        for mut row in rows {
            groups
                .entry(row.remove("supplier").ok_or_else(failed)?)
                .or_default()
                .push(row);
        }
        let mut ranked: Vec<_> = groups.into_iter().collect();
        ranked.sort_by_key(|(_, rows)| std::cmp::Reverse(rows.len()));
        Value::Array(ranked.into_iter().map(|(supplier,evidence)|
            json!({"supplier":supplier,"risks":evidence.len(),"evidence":evidence})).collect())
    } else {
        json!(rows)
    };
    Ok(Json(
        json!({"revision":revision,"capturedAt":time,"rows":results}),
    ))
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_selection_is_closed_and_tenant_is_not_query_text() {
        assert!(template("licenses", "<urn:test>", Some("X")).is_err());
        assert!(template("applications", "<urn:test>", Some("\" } #")).is_err());
        assert!(template("../query", "<urn:test>", None).is_err());
        for kind in [
            "applications",
            "licenses",
            "rejected",
            "rebuilds",
            "suppliers",
        ] {
            let query = template(kind, "<urn:test>", None).unwrap();
            assert!(query.contains("GRAPH <urn:test>"));
            assert!(!query.contains('$'));
        }
    }
}
