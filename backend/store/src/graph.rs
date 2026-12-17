//! IndentiaDB is the only durable store. A revision is immutable. Publishing
//! its rows and advancing the tenant's head is one conditional SPARQL update.
//! Late readers reconstruct the same state by following the verified chain.
use crate::{Error, Result};
use reqwest::{Client, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;
const PREFIX: &str = "PREFIX a: <https://id.indentia.ai/arsenal/_/v1/>\n";
pub fn hash(s: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(s))
}
fn valid(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}
fn unavailable() -> Error {
    Error::Io(std::io::Error::other(
        "IndentiaDB unavailable or rejected request",
    ))
}
#[derive(Clone)]
pub(crate) struct Remote {
    client: Client,
    url: String,
    token: Option<String>,
    pub(crate) graph: String,
}
impl Remote {
    pub fn new(url: &str, tenant: &str, scope: Option<&str>) -> Result<Self> {
        let endpoint = Url::parse(url).map_err(|_| Error::invalid("INDENTIADB_URL"))?;
        let local = matches!(endpoint.host_str(), Some("127.0.0.1" | "[::1]"));
        let token = std::env::var("INDENTIADB_TOKEN")
            .ok()
            .filter(|v| !v.is_empty());
        if tenant.is_empty()
            || tenant.len() > 63
            || tenant.starts_with('-')
            || !tenant
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !(endpoint.scheme() == "https" || local && endpoint.scheme() == "http")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.fragment().is_some()
            || endpoint.query().is_some()
            || (!local && token.is_none())
        {
            return Err(Error::invalid("IndentiaDB endpoint, token or tenant"));
        }
        let mut graph = format!("https://id.indentia.ai/sources/{tenant}/arsenal/registry/v1");
        if let Some(name) = scope {
            graph.push_str(&format!("/test/{}", hash(name)))
        }
        Ok(Self {
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| unavailable())?,
            url: endpoint.as_str().trim_end_matches('/').into(),
            token,
            graph,
        })
    }
    async fn post(&self, path: &str, q: String) -> Result<Value> {
        let mime = if path == "sparql" {
            "application/sparql-query"
        } else {
            "application/sparql-update"
        };
        let mut req = self
            .client
            .post(format!("{}/{path}", self.url))
            .header("Content-Type", mime)
            .header(
                "Accept",
                if path == "sparql" {
                    "application/sparql-results+json"
                } else {
                    "application/json"
                },
            )
            .body(format!("{PREFIX}{q}"));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t)
        }
        let mut response = req.send().await.map_err(|_| unavailable())?;
        if !response.status().is_success() {
            tracing::warn!(status=%response.status(),operation=path,"IndentiaDB request rejected");
            return Err(unavailable());
        }
        let mut buf = vec![];
        while let Some(bytes) = response.chunk().await.map_err(|_| unavailable())? {
            if buf.len() + bytes.len() > 64 * 1024 * 1024 {
                return Err(Error::invalid("oversized IndentiaDB response"));
            }
            buf.extend_from_slice(&bytes);
        }
        serde_json::from_slice(&buf).map_err(|_| unavailable())
    }
    async fn read(&self, key: &str, pred: &str) -> Result<Option<String>> {
        let g = &self.graph;
        let res = self
            .post(
                "sparql",
                format!("SELECT ?v WHERE {{ GRAPH <{g}> {{ <{g}/{key}> a:{pred} ?v }} }} LIMIT 2"),
            )
            .await?;
        let rows = res["results"]["bindings"]
            .as_array()
            .ok_or_else(unavailable)?;
        match rows.as_slice() {
            [] => Ok(None),
            [row] => Ok(Some(
                row["v"]["value"]
                    .as_str()
                    .ok_or_else(unavailable)?
                    .to_owned(),
            )),
            _ => Err(Error::invalid("ambiguous IndentiaDB revision")),
        }
    }
    pub async fn head(&self) -> Result<String> {
        let head = self.read("root", "head").await?.unwrap_or_default();
        if !head.is_empty() && !valid(&head) {
            return Err(Error::invalid("revision id"));
        }
        Ok(head)
    }
    pub async fn load(&self, id: &str) -> Result<String> {
        if !valid(id) {
            return Err(Error::invalid("revision"));
        }
        let data = self
            .read(id, "rows")
            .await?
            .ok_or_else(|| Error::invalid("missing revision"))?;
        if hash(data.as_bytes()) != id {
            return Err(Error::invalid("revision checksum"));
        }
        Ok(data)
    }
    async fn swap(
        &self,
        key: &str,
        pred: &str,
        old: Option<&str>,
        new: &str,
        extra: &str,
    ) -> Result<bool> {
        let g = &self.graph;
        let pattern = format!("<{g}/{key}> a:{pred}");
        let add = format!("GRAPH <{g}> {{ {pattern} {} . {extra} }}", json!(new));
        let q = if let Some(before) = old {
            let rem = format!("GRAPH <{g}> {{ {pattern} {} }}", json!(before));
            format!("DELETE {{ {rem} }} INSERT {{ {add} }} WHERE {{ {rem} }}")
        } else {
            format!("INSERT {{ {add} }} WHERE {{ FILTER NOT EXISTS {{ GRAPH <{g}> {{ {pattern} ?prev }} }} }}")
        };
        let res = self.post("update", q).await?;
        if res["success"] != true {
            return Err(unavailable());
        }
        let expected = 1 + u64::from(old.is_some()) + u64::from(!extra.is_empty());
        match res["affected_triples"].as_u64() {
            Some(0) => Ok(false),
            Some(n) if n == expected => Ok(true),
            _ => Err(unavailable()),
        }
    }
    // Staging is invisible to registry readers until the last conditional update.
    pub(crate) async fn stage(&self, delta: &str) -> Result<String> {
        let id = hash(delta);
        let g = &self.graph;
        let payload = json!(delta);
        let res = self
            .post(
                "update",
                format!("INSERT DATA {{ GRAPH <{g}> {{ <{g}/{id}> a:rows {payload} }} }}"),
            )
            .await?;
        if res["success"] != true || self.load(&id).await? != delta {
            return Err(unavailable());
        }
        Ok(id)
    }
    pub(crate) async fn publish_import(&self, head: &str) -> Result<()> {
        if !valid(head) || !self.swap("root", "head", None, head, "").await? {
            return Err(Error::invalid("import destination is already initialized"));
        }
        Ok(())
    }
    pub async fn commit(&self, parent: &str, delta: &str) -> Result<String> {
        let id = hash(delta);
        let extra = format!("<{}/{id}> a:rows {} .", self.graph, json!(delta));
        if !self
            .swap(
                "root",
                "head",
                (!parent.is_empty()).then_some(parent),
                &id,
                &extra,
            )
            .await?
        {
            return Err(Error::fault(
                "40P01",
                "concurrent IndentiaDB update, retry transaction",
            ));
        }
        Ok(id)
    }
    pub async fn held(&self, key: &str) -> Result<bool> {
        let key = format!("locks/{}", hash(key));
        let Some(value) = self.read(&key, "lease").await? else {
            return Ok(false);
        };
        Ok(value
            .split(':')
            .next()
            .and_then(|n| n.parse::<i64>().ok())
            .ok_or_else(|| Error::invalid("lease time"))?
            > chrono::Utc::now().timestamp_millis())
    }
    pub async fn acquire(&self, key: &str) -> Result<Option<Lease>> {
        let key = format!("locks/{}", hash(key));
        let now = chrono::Utc::now().timestamp_millis();
        let old = self.read(&key, "lease").await?;
        if let Some(v) = &old {
            if v.split(':')
                .next()
                .and_then(|n| n.parse::<i64>().ok())
                .ok_or_else(|| Error::invalid("lease time"))?
                > now
            {
                return Ok(None);
            }
        }
        let owner = Uuid::new_v4();
        let lease = format!("{}:{owner}", now + 60_000);
        if !self.swap(&key, "lease", old.as_deref(), &lease, "").await? {
            return Ok(None);
        }
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let remote = self.clone();
        let task = tokio::spawn(async move {
            let mut value = lease;
            loop {
                tokio::select! {
                _=&mut rx=>{let _=remote.swap(&key,"lease",Some(&value),"0:released","").await;break},
                _=tokio::time::sleep(Duration::from_secs(15))=>{
                let new=format!("{}:{owner}",chrono::Utc::now().timestamp_millis()+60_000);
                if !matches!(remote.swap(&key,"lease",Some(&value),&new,"").await,Ok(true)){tracing::error!("IndentiaDB lease renewal failed");break}
                value=new;
                }
                }
            }
        });
        Ok(Some(Lease {
            release: Arc::new(tx),
            task,
        }))
    }
}
pub struct Lease {
    release: Arc<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}
impl Lease {
    pub async fn release(self) {
        drop(self.release);
        let _ = self.task.await;
    }
}
