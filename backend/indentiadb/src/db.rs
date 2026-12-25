use anyhow::{ensure, Context};
use axum::http::StatusCode as Code;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
pub type ApiResult<T> = Result<T, Code>;
pub fn unavailable<T>(_: T) -> Code {
    Code::SERVICE_UNAVAILABLE
}
pub fn sha(s: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(s))
}
pub fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub fn literal(s: &str) -> String {
    json!(s).to_string()
}
pub type Row = BTreeMap<String, String>;
pub type Db = Arc<Connection>;

pub struct Connection {
    pub tenant: String,
    pub ns: String,
    pub catalog: Option<String>,
    pub root: PathBuf,
    pub model_store: Option<object_store::aws::AmazonS3>,
    url: String,
    token: Option<String>,
    client: reqwest::Client,
}
impl Connection {
    pub fn configured() -> anyhow::Result<Db> {
        let var = |name: &str| std::env::var(name);
        let tenant = var("ARSENAL_TENANT").context("ARSENAL_TENANT")?;
        ensure!(
            !tenant.is_empty()
                && tenant.len() <= 63
                && !tenant.starts_with('-')
                && tenant
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'-'),
            "Invalid tenant"
        );
        let ns = format!("https://id.indentia.ai/sources/{tenant}/arsenal/");
        let endpoint = reqwest::Url::parse(&var("INDENTIADB_URL")?)?;
        let local = matches!(endpoint.host_str(), Some("127.0.0.1" | "[::1]"));
        let token = var("INDENTIADB_TOKEN").ok().filter(|v| !v.is_empty());
        ensure!(
            (endpoint.scheme() == "https" || (local && endpoint.scheme() == "http"))
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.fragment().is_none()
                && endpoint.query().is_none()
                && (local || token.is_some()),
            "Invalid IndentiaDB connection"
        );
        let catalog = var("ARSENAL_CATALOG").ok();
        ensure!(catalog.as_deref().is_none_or(digest), "Invalid catalog");
        let root = PathBuf::from(var("ARSENAL_BLOB_ROOT")?);
        ensure!(root.is_absolute(), "Expected absolute blob directory");
        std::fs::create_dir_all(&root)?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Arc::new(Self {
            tenant,
            ns,
            catalog,
            root,
            model_store: super::models::storage::configured()?,
            url: endpoint.as_str().trim_end_matches('/').into(),
            token,
            client,
        }))
    }
    pub(crate) async fn post(&self, path: &str, query: &str) -> ApiResult<Value> {
        let mut req = self
            .client
            .post(format!("{}/{path}", self.url))
            .header(
                "Content-Type",
                if path == "sparql" {
                    "application/sparql-query"
                } else {
                    "application/sparql-update"
                },
            )
            .header(
                "Accept",
                if path == "sparql" {
                    "application/sparql-results+json"
                } else {
                    "application/json"
                },
            )
            .body(format!(
                "PREFIX a: <https://id.indentia.ai/arsenal/_/v1/>\n{query}"
            ));
        if let Some(token) = &self.token {
            req = req.bearer_auth(token)
        }
        let mut res = req
            .send()
            .await
            .map_err(unavailable)?
            .error_for_status()
            .map_err(unavailable)?;
        let mut buf = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(unavailable)? {
            if buf.len() + chunk.len() > 32 * 1024 * 1024 {
                return Err(Code::SERVICE_UNAVAILABLE);
            }
            buf.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&buf).map_err(unavailable)
    }
    pub async fn select(&self, query: &str) -> ApiResult<Vec<Row>> {
        let body = self.post("sparql", query).await?;
        body["results"]["bindings"]
            .as_array()
            .ok_or(Code::SERVICE_UNAVAILABLE)?
            .iter()
            .map(|r| {
                r.as_object()
                    .ok_or(Code::SERVICE_UNAVAILABLE)?
                    .iter()
                    .map(|(k, v)| {
                        Ok((
                            k.clone(),
                            v["value"]
                                .as_str()
                                .ok_or(Code::SERVICE_UNAVAILABLE)?
                                .to_owned(),
                        ))
                    })
                    .collect()
            })
            .collect()
    }
    pub async fn ready(&self) -> ApiResult<()> {
        let ns = &self.ns;
        let query = if let Some(c) = &self.catalog {
            format!("GRAPH <{ns}catalogs> {{ <{ns}catalog/{c}> a:count ?n }}")
        } else {
            format!("GRAPH <{ns}accounts> {{ ?s a:value ?n }}")
        };
        if self
            .select(&format!("SELECT ?n WHERE {{ {query} }} LIMIT 1"))
            .await?
            .is_empty()
        {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        Ok(())
    }
    pub async fn read(&self, table: &str, key: &str) -> ApiResult<Option<Value>> {
        let graph = format!("{}{table}", self.ns);
        let rows = self
            .select(&format!(
                "SELECT ?v WHERE {{ GRAPH <{graph}> {{ <{graph}/{}> a:value ?v }} }} LIMIT 2",
                sha(key)
            ))
            .await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let val: Value = serde_json::from_str(row.get("v").ok_or(Code::SERVICE_UNAVAILABLE)?)
            .map_err(unavailable)?;
        if rows.len() != 1 || val["key"] != key || !val["version"].is_string() {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        Ok(Some(val))
    }
    // Never reserialize another writer's JSON for the WHERE clause. Field
    // order differs between languages. Compare the original RDF literal.
    pub async fn write(
        &self,
        table: &str,
        key: &str,
        before: Option<&str>,
        data: &Value,
    ) -> ApiResult<()> {
        let g = format!("{}{table}", self.ns);
        let s = format!("<{g}/{}>", sha(key));
        let record = json!({"key":key,"version":uuid::Uuid::new_v4(),"data":data});
        let value = literal(&record.to_string());
        let old_hash = before
            .map(serde_json::from_str::<Value>)
            .transpose()
            .map_err(unavailable)?
            .map(|r| r["data"]["sha256"].clone())
            .filter(|v| v != &data["sha256"]);
        let facets = if table == "jobs" {
            r#" ; a:queued "yes""#.to_owned()
        } else if before.is_none() {
            format!(
                " ; a:repository {} ; a:path {} ; a:sha256 {}",
                data["repository"], data["path"], data["sha256"]
            )
        } else if old_hash.is_some() {
            format!(" ; a:sha256 {}", data["sha256"])
        } else {
            String::new()
        };
        let add = format!("GRAPH <{g}> {{ {s} a:value {value}{facets} }}");
        let query = if let Some(old) = before {
            let removed = old_hash
                .as_ref()
                .map(|h| format!(" ; a:sha256 {h}"))
                .unwrap_or_default();
            let old = format!("GRAPH <{g}> {{ {s} a:value {}{removed} }}", literal(old));
            format!("DELETE {{ {old} }} INSERT {{ {add} }} WHERE {{ {old} }}")
        } else {
            format!("INSERT {{ {add} }} WHERE {{ FILTER NOT EXISTS {{ GRAPH <{g}> {{ {s} a:value ?prev }} }} }}")
        };
        let result = self.post("update", &query).await?;
        if result["success"] != true {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        let expected = if (before.is_some() && old_hash.is_none()) || table == "jobs" {
            2
        } else {
            4
        };
        match result["affected_triples"].as_u64() {
            Some(0) => Err(Code::CONFLICT),
            Some(n) if n == expected => Ok(()),
            _ => Err(Code::SERVICE_UNAVAILABLE),
        }
    }
}

#[cfg(test)]
pub(crate) fn test_db() -> Db {
    let root = std::env::temp_dir().join(format!("arsenal-hub-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("test root");
    Arc::new(Connection {
        tenant: "test".into(),
        ns: "https://id.indentia.ai/sources/test/arsenal/".into(),
        catalog: None,
        root,
        model_store: None,
        url: "http://127.0.0.1:1".into(),
        token: None,
        client: reqwest::Client::new(),
    })
}
