//! Webhook delivery (REQ-NEXUS-SYSTEM-043..046).
//!
//! The Nexus layer publishes what happened ([`Event`]) at the point where it
//! still knows the whole object: the repository handlers, the content
//! dispatcher, the component/asset deletes, the capability handler and, for
//! the configuration writes that are a plain "created"/"changed" record,
//! [`audit_layer`], which matches the request against [`AUDITED`]. Events go
//! onto a bounded queue (fire-and-forget: a full queue drops the event); one
//! worker resolves the enabled `webhook.global` / `webhook.repository`
//! capabilities each event concerns, renders the body and `POST`s it,
//! SSRF-checked, with the `X-Nexus-Webhook-*` headers and, with a secret, the
//! HMAC-SHA1 signature of the exact body bytes.
//!
//! The initiator (`<user>/<client address>`) is the request's, carried in a
//! task-local that [`audit_layer`] scopes around every Nexus request.

use std::sync::OnceLock;

use arsenal_store::StorePool;
use axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::{Method, StatusCode},
    middleware::Next,
    response::Response,
};
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha1::Sha1;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::compat::nexus::auth::NexusPrincipal;
use crate::compat::nexus::content::assets::timestamp;
use crate::compat::nexus::ids;
use crate::compat::nexus::ssrf;
use crate::compat::nexus::system::{capabilities, status, task_catalog};
use crate::compat::nexus::SERVER_HEADER;

/// Pending deliveries before new events are dropped.
const QUEUE: usize = 1024;
/// The request bodies [`audit_layer`] reads to name the audited object.
const AUDIT_BODY_LIMIT: usize = 256 * 1024;
const CONTENT_TYPE: &str = "application/json; charset=UTF-8";

/// What a webhook can be told about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Created,
    Updated,
    Deleted,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::Updated => "UPDATED",
            Self::Deleted => "DELETED",
        }
    }
}

/// A repository as the events name it.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoRef {
    pub name: String,
    pub format: String,
    pub kind: String,
}

/// An asset as the events name it.
#[derive(Debug, Clone, PartialEq)]
pub struct AssetRef {
    pub repo: String,
    pub format: String,
    pub blob_store: String,
    pub id: Uuid,
    /// The path below the repository, with its leading `/`.
    pub path: String,
    pub storage_key: String,
}

impl AssetRef {
    /// The asset's component coordinate `(name, group, version)` as the
    /// component events show it: the path and its directory for raw, the
    /// file name otherwise.
    fn component(&self) -> (String, String, String) {
        let dir = match self.path.rfind('/') {
            Some(0) | None => "/".to_string(),
            Some(i) => self.path[..i].to_string(),
        };
        (self.path.clone(), dir, String::new())
    }

    /// The `repository.asset` audit attributes.
    fn audit_attributes(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("repository.name".into(), json!(self.repo));
        m.insert("path".into(), json!(self.path));
        m.insert("kind".into(), json!("ASSET"));
        m.insert(
            "blob.path".into(),
            json!(format!(
                "{}/content/{}",
                self.blob_store,
                self.storage_key.trim_start_matches('/')
            )),
        );
        m
    }
}

/// One thing that happened.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Repository(Action, RepoRef),
    Component(Action, AssetRef),
    Asset(Action, AssetRef),
    Audit {
        domain: String,
        kind: String,
        context: String,
        attributes: Map<String, Value>,
    },
}

/// The webhook family an event goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    GlobalRepository,
    GlobalAudit,
    RepositoryComponent,
    RepositoryAsset,
}

impl Family {
    fn header(self) -> &'static str {
        match self {
            Self::GlobalRepository => "rm:global:repository",
            Self::GlobalAudit => "rm:global:audit",
            Self::RepositoryComponent => "rm:repository:component",
            Self::RepositoryAsset => "rm:repository:asset",
        }
    }

    /// `(capability type, event name in its `names`)`.
    fn subscription(self) -> (&'static str, &'static str) {
        match self {
            Self::GlobalRepository => ("webhook.global", "repository"),
            Self::GlobalAudit => ("webhook.global", "audit"),
            Self::RepositoryComponent => ("webhook.repository", "component"),
            Self::RepositoryAsset => ("webhook.repository", "asset"),
        }
    }
}

impl Event {
    fn family(&self) -> Family {
        match self {
            Self::Repository(..) => Family::GlobalRepository,
            Self::Component(..) => Family::RepositoryComponent,
            Self::Asset(..) => Family::RepositoryAsset,
            Self::Audit { .. } => Family::GlobalAudit,
        }
    }

    /// The repository a repository webhook must select, if any.
    fn repository(&self) -> Option<&str> {
        match self {
            Self::Component(_, a) | Self::Asset(_, a) => Some(&a.repo),
            _ => None,
        }
    }
}

/// An event with the request facts it was published under.
#[derive(Debug, Clone)]
struct Envelope {
    event: Event,
    initiator: String,
    at: chrono::DateTime<Utc>,
}

/// The JSON body of `env` (exact key sets of REQ-044/045/046).
fn render(env: &Envelope, node_id: &str) -> Value {
    let ts = timestamp(&env.at);
    match &env.event {
        Event::Repository(action, r) => json!({
            "timestamp": ts,
            "nodeId": node_id,
            "initiator": env.initiator,
            "action": action.as_str(),
            "repository": {"format": r.format, "name": r.name, "type": r.kind},
        }),
        Event::Component(action, a) => {
            let (name, group, version) = a.component();
            let hex = a.id.simple().to_string();
            json!({
                "timestamp": ts,
                "nodeId": node_id,
                "initiator": env.initiator,
                "repositoryName": a.repo,
                "action": action.as_str(),
                "component": {
                    "id": hex,
                    "componentId": ids::encode(&a.repo, a.id),
                    "format": a.format,
                    "name": name,
                    "group": group,
                    "version": version,
                },
            })
        }
        Event::Asset(action, a) => json!({
            "timestamp": ts,
            "nodeId": node_id,
            "initiator": env.initiator,
            "repositoryName": a.repo,
            "action": action.as_str(),
            "asset": {
                "id": a.id.simple().to_string(),
                "assetId": ids::encode(&a.repo, a.id),
                "format": a.format,
                "name": a.path,
            },
        }),
        Event::Audit {
            domain,
            kind,
            context,
            attributes,
        } => json!({
            "nodeId": node_id,
            "initiator": env.initiator,
            "audit": {
                "domain": domain,
                "type": kind,
                "context": context,
                "attributes": attributes,
            },
        }),
    }
}

/// Lowercase hex HMAC-SHA1 of `body` keyed with `secret`.
pub fn signature(secret: &str, body: &[u8]) -> String {
    let mut mac =
        <Hmac<Sha1> as Mac>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

/// The event names of a webhook capability's `names` property.
fn names(cap: &capabilities::Capability) -> impl Iterator<Item = &str> {
    cap.properties
        .get("names")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
}

/// Whether the enabled capability `cap` subscribes to `event`.
fn subscribes(cap: &capabilities::Capability, event: &Event) -> bool {
    let (ty, name) = event.family().subscription();
    if !cap.enabled || cap.ty != ty || !names(cap).any(|n| n == name) {
        return false;
    }
    match event.repository() {
        Some(repo) => cap
            .properties
            .get("repository")
            .and_then(Value::as_str)
            .is_some_and(|r| r.eq_ignore_ascii_case(repo)),
        None => true,
    }
}

// ------------------------------------------------------------- publishing

static QUEUE_TX: OnceLock<mpsc::Sender<Envelope>> = OnceLock::new();

tokio::task_local! {
    static INITIATOR: String;
}

/// The initiator of the current request (`<user>/<address>`), `*SYSTEM`
/// outside one.
fn initiator() -> String {
    INITIATOR
        .try_with(Clone::clone)
        .unwrap_or_else(|_| "*SYSTEM".to_string())
}

/// Queue `event` for delivery; a no-op before [`install`] or when the
/// queue is full.
pub fn publish(event: Event) {
    let Some(tx) = QUEUE_TX.get() else { return };
    let env = Envelope {
        event,
        initiator: initiator(),
        at: Utc::now(),
    };
    if tx.try_send(env).is_err() {
        tracing::warn!("nexus webhooks: delivery queue full, event dropped");
    }
}

/// Publish an audit record.
pub fn audit(domain: &str, kind: &str, context: &str, attributes: Map<String, Value>) {
    publish(Event::Audit {
        domain: domain.into(),
        kind: kind.into(),
        context: context.into(),
        attributes,
    });
}

/// The repository lifecycle: the global repository event and the audit
/// records Nexus writes for it (`created, started` / `stopped, updated[,
/// started]` / `stopped, deleted, destroyed`).
pub fn repository(action: Action, r: RepoRef, online: bool, config: Option<&Map<String, Value>>) {
    let mut attrs = Map::new();
    attrs.insert("name".into(), json!(r.name));
    attrs.insert("format".into(), json!(r.format));
    attrs.insert("type".into(), json!(r.kind));
    if action == Action::Created {
        if let Some(config) = config {
            for (k, v) in config {
                if !attrs.contains_key(k) {
                    attrs.insert(k.clone(), v.clone());
                }
            }
        }
        attrs.insert("online".into(), json!(online));
    }
    let records: &[&str] = match (action, online) {
        (Action::Created, true) => &["created", "started"],
        (Action::Created, false) => &["created"],
        (Action::Updated, true) => &["stopped", "updated", "started"],
        (Action::Updated, false) => &["stopped", "updated"],
        (Action::Deleted, _) => &["stopped", "deleted", "destroyed"],
    };
    for kind in records {
        audit("repository", kind, &r.name, attrs.clone());
    }
    publish(Event::Repository(action, r));
}

/// An upload (`created` = no live asset was at the path before).
pub fn uploaded(a: AssetRef, created: bool) {
    let attrs = a.audit_attributes();
    if created {
        audit("repository.component", "created", &a.path, attrs.clone());
        audit("repository.asset", "created", &a.path, attrs);
        publish(Event::Component(Action::Created, a.clone()));
        publish(Event::Asset(Action::Created, a));
    } else {
        audit("repository.asset", "updated-uploaded", &a.path, attrs);
        publish(Event::Asset(Action::Updated, a));
    }
}

/// An asset about to be deleted.
pub fn asset_deleting(a: &AssetRef) {
    audit(
        "repository.asset",
        "assetpredeleteevent",
        &a.path,
        a.audit_attributes(),
    );
}

/// An asset deleted.
pub fn asset_deleted(a: AssetRef) {
    audit("repository.asset", "deleted", &a.path, a.audit_attributes());
    publish(Event::Asset(Action::Deleted, a));
}

/// A component deleted (`a` is the asset naming it).
pub fn component_deleted(a: AssetRef) {
    let attrs = a.audit_attributes();
    audit(
        "repository.component",
        "componentpredeleteevent",
        &a.path,
        attrs.clone(),
    );
    audit("repository.component", "deleted", &a.path, attrs);
    publish(Event::Component(Action::Deleted, a));
}

/// The live asset at `path` of `repository_id`: `(id, storage key)`.
pub async fn live_asset(db: &StorePool, repository_id: Uuid, path: &str) -> Option<(Uuid, String)> {
    let bare = path.trim_start_matches('/');
    arsenal_store::query_as(
        "SELECT id, storage_key FROM artifacts \
          WHERE repository_id = $1 AND path IN ($2, '/' || $2) AND is_deleted = false \
          ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(repository_id)
    .bind(bare)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// The capability audit attributes (`property.*` without secrets).
pub fn capability_attributes(cap: &capabilities::Capability, active: bool) -> Map<String, Value> {
    let secrets = capabilities::secret_fields(&cap.ty);
    let mut m = Map::new();
    m.insert("id".into(), json!(cap.id));
    m.insert("type".into(), json!(cap.ty));
    m.insert("enabled".into(), json!(cap.enabled.to_string()));
    m.insert("active".into(), json!(active.to_string()));
    m.insert("failed".into(), json!("false"));
    for (k, v) in &cap.properties {
        if !secrets.contains(k) {
            m.insert(format!("property.{k}"), v.clone());
        }
    }
    m
}

/// A capability created (and, when it came up active, activated).
pub fn audit_capability(cap: &capabilities::Capability, active: bool) {
    let attrs = capability_attributes(cap, active);
    audit("capability", "created", &cap.ty, attrs.clone());
    if active {
        audit("capability", "activated", &cap.ty, attrs);
    }
}

// ----------------------------------------------------- the request layer

/// A configuration write audited from the request alone: `(method, path
/// prefix, exact path?, success status, domain, records, context)`.
struct Audited {
    method: Method,
    path: &'static str,
    exact: bool,
    status: StatusCode,
    domain: &'static str,
    records: &'static [&'static str],
    context: Context,
}

#[derive(Clone, Copy)]
enum Context {
    /// A field of the JSON body.
    Field(&'static str),
    /// The template name of the task type in the body.
    TaskType,
    /// The literal `system`.
    System,
}

fn audited() -> &'static [Audited] {
    static A: OnceLock<Vec<Audited>> = OnceLock::new();
    A.get_or_init(|| {
        let row = |method: Method,
                   path: &'static str,
                   exact: bool,
                   status: StatusCode,
                   domain: &'static str,
                   records: &'static [&'static str],
                   context: Context| Audited {
            method,
            path,
            exact,
            status,
            domain,
            records,
            context,
        };
        use Context::*;
        vec![
            row(
                Method::POST,
                "/service/rest/v1/security/users",
                true,
                StatusCode::OK,
                "security.user",
                &["created"],
                Field("userId"),
            ),
            row(
                Method::POST,
                "/service/rest/v1/security/roles",
                true,
                StatusCode::OK,
                "security.role",
                &["created"],
                Field("id"),
            ),
            row(
                Method::POST,
                "/service/rest/v1/security/privileges/",
                false,
                StatusCode::CREATED,
                "security.privilege",
                &["created"],
                Field("name"),
            ),
            row(
                Method::POST,
                "/service/rest/v1/security/content-selectors",
                true,
                StatusCode::NO_CONTENT,
                "ContentSelector",
                &["created"],
                Field("name"),
            ),
            row(
                Method::POST,
                "/service/rest/v1/routing-rules",
                true,
                StatusCode::NO_CONTENT,
                "RoutingRule",
                &["created"],
                Field("name"),
            ),
            row(
                Method::POST,
                "/service/rest/v1/blobstores/file",
                true,
                StatusCode::NO_CONTENT,
                "blobstore",
                &["created", "started"],
                Field("name"),
            ),
            row(
                Method::POST,
                "/service/rest/internal/cleanup-policies",
                true,
                StatusCode::OK,
                "cleanupPolicy",
                &["created"],
                Field("name"),
            ),
            row(
                Method::POST,
                "/service/rest/v1/tasks",
                true,
                StatusCode::CREATED,
                "tasks",
                &["scheduled"],
                TaskType,
            ),
            row(
                Method::PUT,
                "/service/rest/v1/security/anonymous",
                true,
                StatusCode::OK,
                "security.anonymous",
                &["changed"],
                System,
            ),
            row(
                Method::PUT,
                "/service/rest/v1/http",
                true,
                StatusCode::NO_CONTENT,
                "httpclient",
                &["changed"],
                System,
            ),
        ]
    })
}

fn audited_of<'a>(method: &Method, path: &str) -> Option<&'a Audited> {
    audited().iter().find(|a| {
        a.method == *method
            && if a.exact {
                path == a.path
            } else {
                path.strip_prefix(a.path)
                    .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
            }
    })
}

fn context_of(context: Context, body: &Value) -> Option<String> {
    match context {
        Context::Field(f) => body.get(f).and_then(Value::as_str).map(str::to_string),
        Context::TaskType => {
            let ty = body.get("type").and_then(Value::as_str)?;
            Some(
                task_catalog::lookup(ty)
                    .type_name()
                    .unwrap_or(ty)
                    .to_string(),
            )
        }
        Context::System => Some("system".into()),
    }
}

/// `<user>/<address>` of a request.
fn initiator_of(request: &Request) -> String {
    let user = match request.extensions().get::<NexusPrincipal>() {
        Some(NexusPrincipal::User(ext)) => ext.username.clone(),
        Some(NexusPrincipal::Anonymous { user_id }) => user_id.clone(),
        _ => "anonymous".to_string(),
    };
    let ip = crate::api::middleware::client_ip::current_client_ip().or_else(|| {
        request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip())
    });
    match ip {
        Some(ip) => format!("{user}/{ip}"),
        None => user,
    }
}

/// Scopes the request's initiator around the handler and writes the
/// [`AUDITED`] records of a successful configuration write.
pub async fn audit_layer(request: Request, next: Next) -> Response {
    let who = initiator_of(&request);
    let Some(entry) = audited_of(request.method(), request.uri().path()) else {
        return INITIATOR.scope(who, next.run(request)).await;
    };
    let (parts, body) = request.into_parts();
    #[allow(clippy::disallowed_methods)]
    // STREAMING-EXEMPT: a configuration-write JSON document, capped at AUDIT_BODY_LIMIT (256 KiB);
    // not content (#1608)
    let read = to_bytes(body, AUDIT_BODY_LIMIT).await;
    let bytes = match read {
        Ok(b) => b,
        Err(_) => {
            let mut r = Response::new(Body::empty());
            *r.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
            return r;
        }
    };
    let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let request = Request::from_parts(parts, Body::from(bytes));
    INITIATOR
        .scope(who, async move {
            let response = next.run(request).await;
            if response.status() == entry.status {
                if let Some(ctx) = context_of(entry.context, &parsed) {
                    for kind in entry.records {
                        audit(entry.domain, kind, &ctx, Map::new());
                    }
                }
            }
            response
        })
        .await
}

// ------------------------------------------------------------- delivery

/// Start the delivery worker (once per process).
pub fn install(db: StorePool) {
    if QUEUE_TX.get().is_some() {
        return;
    }
    let (tx, rx) = mpsc::channel(QUEUE);
    if QUEUE_TX.set(tx).is_ok() {
        tokio::spawn(worker(db, rx));
    }
}

async fn worker(db: StorePool, mut rx: mpsc::Receiver<Envelope>) {
    // The connection resolves through the SSRF guard (with the Nexus
    // allow-list), so a name that re-resolves to an internal address after
    // `check_host` passed it is still refused. Never the unguarded default.
    let client = match crate::services::http_client::plain_client_builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(crate::services::ssrf_dns::ssrf_guard_resolver())
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "nexus webhooks: no delivery client");
            return;
        }
    };
    let mut node_id: Option<String> = None;
    while let Some(env) = rx.recv().await {
        let caps = match capabilities::list(&db).await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(error = %e, "nexus webhooks: capabilities not readable");
                continue;
            }
        };
        let targets: Vec<_> = caps
            .into_iter()
            .filter(|c| subscribes(c, &env.event))
            .collect();
        if targets.is_empty() {
            continue;
        }
        if node_id.is_none() {
            node_id = status::node_id(&db).await.ok();
        }
        let body = render(&env, node_id.as_deref().unwrap_or_default()).to_string();
        let family = env.event.family();
        for cap in targets {
            let Some(url) = cap.properties.get("url").and_then(Value::as_str) else {
                continue;
            };
            let secret = cap
                .properties
                .get("secret")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            if let Err(block) = ssrf::check_host(&db, url).await {
                tracing::warn!(
                    url,
                    reason = block.message(),
                    "nexus webhooks: target refused"
                );
                continue;
            }
            let mut req = client
                .post(url)
                .header(reqwest::header::CONTENT_TYPE, CONTENT_TYPE)
                .header(reqwest::header::USER_AGENT, SERVER_HEADER)
                .header("X-Nexus-Webhook-ID", family.header())
                .header("X-Nexus-Webhook-Delivery", Uuid::new_v4().to_string());
            if let Some(secret) = secret {
                req = req.header(
                    "X-Nexus-Webhook-Signature",
                    signature(secret, body.as_bytes()),
                );
            }
            let req = req.body(body.clone());
            tokio::spawn(async move {
                if let Err(e) = req.send().await {
                    tracing::warn!(error = %e, "nexus webhooks: delivery failed");
                }
            });
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn asset() -> AssetRef {
        AssetRef {
            repo: "r".into(),
            format: "raw".into(),
            blob_store: "default".into(),
            id: Uuid::from_u128(7),
            path: "/d/a.txt".into(),
            storage_key: "ab/cd".into(),
        }
    }

    fn env(event: Event) -> Envelope {
        Envelope {
            event,
            initiator: "admin/127.0.0.1".into(),
            at: chrono::DateTime::parse_from_rfc3339("2026-11-26T10:11:12.345Z")
                .unwrap()
                .with_timezone(&Utc),
        }
    }

    fn keys(v: &Value) -> Vec<String> {
        let mut k: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    }

    #[test]
    fn signature_is_hex_hmac_sha1() {
        // RFC 2202 test case 2.
        assert_eq!(
            signature("Jefe", b"what do ya want for nothing?"),
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
        );
    }

    #[test]
    fn repository_body() {
        let r = RepoRef {
            name: "r".into(),
            format: "raw".into(),
            kind: "hosted".into(),
        };
        let b = render(&env(Event::Repository(Action::Deleted, r)), "N");
        assert_eq!(
            keys(&b),
            ["action", "initiator", "nodeId", "repository", "timestamp"]
        );
        assert_eq!(b["action"], "DELETED");
        assert_eq!(b["timestamp"], "2026-11-26T10:11:12.345+00:00");
        assert_eq!(
            b["repository"],
            json!({"format":"raw","name":"r","type":"hosted"})
        );
    }

    #[test]
    fn component_and_asset_bodies() {
        let c = render(&env(Event::Component(Action::Created, asset())), "N");
        assert_eq!(
            keys(&c),
            [
                "action",
                "component",
                "initiator",
                "nodeId",
                "repositoryName",
                "timestamp"
            ]
        );
        assert_eq!(
            keys(&c["component"]),
            ["componentId", "format", "group", "id", "name", "version"]
        );
        assert_eq!(c["component"]["group"], "/d");
        assert_eq!(c["component"]["version"], "");
        let id = c["component"]["id"].as_str().unwrap();
        assert_eq!(
            ids::decode(c["component"]["componentId"].as_str().unwrap()),
            Some(("r".into(), Uuid::from_u128(7)))
        );
        assert_eq!(id.len(), 32);
        let a = render(&env(Event::Asset(Action::Updated, asset())), "N");
        assert_eq!(keys(&a["asset"]), ["assetId", "format", "id", "name"]);
        assert_eq!(a["asset"]["name"], "/d/a.txt");
    }

    #[test]
    fn audit_body_has_no_timestamp() {
        let a = asset().audit_attributes();
        assert_eq!(
            keys(&Value::Object(a.clone())),
            ["blob.path", "kind", "path", "repository.name"]
        );
        assert_eq!(a["blob.path"], "default/content/ab/cd");
        let b = render(
            &env(Event::Audit {
                domain: "x".into(),
                kind: "created".into(),
                context: "c".into(),
                attributes: a,
            }),
            "N",
        );
        assert_eq!(keys(&b), ["audit", "initiator", "nodeId"]);
        assert_eq!(
            keys(&b["audit"]),
            ["attributes", "context", "domain", "type"]
        );
    }

    fn cap(ty: &str, enabled: bool, props: Value) -> capabilities::Capability {
        capabilities::Capability {
            id: "c".into(),
            ty: ty.into(),
            enabled,
            notes: None,
            properties: props.as_object().unwrap().clone(),
        }
    }

    #[test]
    fn subscriptions() {
        let repo_ev = Event::Repository(
            Action::Created,
            RepoRef {
                name: "r".into(),
                format: "raw".into(),
                kind: "hosted".into(),
            },
        );
        let global = cap("webhook.global", true, json!({"names":"audit, repository"}));
        assert!(subscribes(&global, &repo_ev));
        assert!(!subscribes(
            &cap("webhook.global", false, json!({"names":"repository"})),
            &repo_ev
        ));
        assert!(!subscribes(
            &global,
            &Event::Asset(Action::Created, asset())
        ));
        let hook = cap(
            "webhook.repository",
            true,
            json!({"names":"component,asset","repository":"R"}),
        );
        assert!(subscribes(&hook, &Event::Asset(Action::Created, asset())));
        let mut other = asset();
        other.repo = "o".into();
        assert!(!subscribes(
            &hook,
            &Event::Component(Action::Created, other)
        ));
        assert!(!subscribes(&hook, &repo_ev));
    }

    #[test]
    fn audited_requests() {
        assert_eq!(
            audited_of(
                &Method::POST,
                "/service/rest/v1/security/privileges/wildcard"
            )
            .unwrap()
            .domain,
            "security.privilege"
        );
        assert!(audited_of(&Method::POST, "/service/rest/v1/security/privileges/a/b").is_none());
        assert!(audited_of(&Method::GET, "/service/rest/v1/http").is_none());
        assert_eq!(
            context_of(Context::Field("name"), &json!({"name":"n"})).as_deref(),
            Some("n")
        );
        assert_eq!(
            context_of(Context::System, &Value::Null).as_deref(),
            Some("system")
        );
        assert_eq!(
            context_of(
                Context::TaskType,
                &json!({"type":"repository.docker.upload-purge"})
            )
            .as_deref(),
            Some("Docker - Delete incomplete uploads")
        );
    }

    #[test]
    fn repository_attributes_and_capability_attributes() {
        let c = cap(
            "webhook.global",
            true,
            json!({"names":"audit","url":"http://x/a","secret":"s"}),
        );
        let a = capability_attributes(&c, true);
        assert_eq!(a["property.names"], "audit");
        assert!(!a.contains_key("property.secret"));
        assert_eq!(a["enabled"], "true");
        assert_eq!(
            Event::Asset(Action::Created, asset()).family().header(),
            "rm:repository:asset"
        );
        assert_eq!(initiator(), "*SYSTEM");
    }
}
