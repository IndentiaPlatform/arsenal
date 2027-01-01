//! Build scans over HTTP (plan task 5.4; REQ-XRAY-DATA-023, 024, 025, 060).
//!
//! - `POST /xray/api/v2/ci/build` `{"build_name","build_number"}` answers
//!   `200 {"info":"Scan of build <n> is in progress"}`;
//!   `GET /xray/api/v2/ci/build/<n>/<number>` (query
//!   `include_vulnerabilities`) answers the scan result `jf build-scan`
//!   reads, with the original's "runs in parallel" `info` when no watch with
//!   a fail-build rule covers the build, and `Build <n> is not selected for
//!   indexing` for a build off the indexing list.
//! - `POST /xray/api/v1/build/status` `{"name","number"}`: the artifact
//!   status shape with `component_id: build://<n>:<number>`.
//! - `GET /xray/api/v1/summary/build` and its `v2` twin, `GET
//!   /xray/api/v1/details/build`, `POST /xray/api/v1/dependencyGraph/build`
//!   and `buildDelta`, and the `400` of `POST /xray/api/v1/diff/build`.
//!
//! The build's content is derived from its artifacts
//! ([`crate::compat::scan::build`]).

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::scan::build::{self, BuildRun};
use crate::compat::scan::evaluate::{self, ArtifactRef, Input, Violation};
use crate::compat::scan::findings;
use crate::compat::scan::graph::{self, Rendering};
use crate::compat::scan::state::{self, Status};
use crate::compat::scan::view::{self, ComponentView, IssueView};
use crate::compat::xray::graph::{component_node, field};
use crate::compat::xray::index_lists::build_indexed;
use crate::compat::xray::scan_graph::{flag, query_pairs};
use crate::compat::xray::summary::{
    internal, issue_doc, licenses_doc, pkg_type_wire, scanned, Located, ENRICH_BUDGET,
};
use crate::compat::xray::wire::{parse_object, BodyError};

/// The `400` of a `build/status` body without name or number.
pub const MANDATORY: &str = "Mandatory fields are missing";
/// The `400` of a graph or delta body without a build name.
pub const MISSING_NAME: &str = "Request payload is invalid as Missing build name";
/// The `400` of a graph or delta body without a build number.
pub const MISSING_NUMBER: &str = "Request payload is invalid as Missing build number";
/// The `400` of a build diff without both component ids.
pub const DIFF_IDS: &str = "SourceComponentId and TargetComponentId are required";
/// The `errors[].error` of a v2 summary while the build is being scanned.
pub const IN_PROGRESS: &str = "Build scan is in progress";

type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v2/ci/build", post(ci_start))
        .route("/xray/api/v2/ci/build/scanResult", post(ci_scan_result))
        .route("/xray/api/v2/ci/build/{name}/{number}", get(ci_result))
        .route("/xray/api/v1/build/status", post(build_status))
        .route("/xray/api/v1/summary/build", get(summary_v1))
        .route("/xray/api/v2/summary/build", get(summary_v2))
        .route("/xray/api/v1/details/build", get(details))
        .route("/xray/api/v1/dependencyGraph/build", post(dependency_graph))
        .route("/xray/api/v1/dependencyGraph/buildDelta", post(delta))
        .route("/xray/api/v1/diff/build", post(diff))
}

// ---------------------------------------------------------------------------
// Pure shapers
// ---------------------------------------------------------------------------

/// The `info` of a started scan.
pub fn in_progress_info(name: &str) -> String {
    format!("Scan of build {name} is in progress")
}

/// The `info` of a build off the indexing list.
pub fn not_indexed_info(name: &str) -> String {
    format!("Build {name} is not selected for indexing")
}

/// The `400` text of a body naming no build or no number.
pub fn missing(name: &str, number: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some(MISSING_NAME)
    } else if number.is_empty() {
        Some(MISSING_NUMBER)
    } else {
        None
    }
}

/// The `build` block of summaries, graphs and deltas.
pub fn build_block(name: &str, number: &str, sha256: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("name".into(), json!(name));
    m.insert("path".into(), json!(build::wire_path(name)));
    m.insert("pkg_type".into(), json!("Build"));
    m.insert("sha256".into(), json!(sha256));
    m.insert("component_id".into(), json!(build::short_id(name, number)));
    m
}

/// The `build/status` document: the artifact status shape for a build.
pub fn status_doc(name: &str, number: &str, sca: Status, covered: bool) -> Value {
    let time = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let violations = match (covered, sca) {
        (false, _) => Status::NotScanned,
        (true, s) if s.is_final() => Status::Done,
        (true, _) => Status::Pending,
    };
    json!({
        "component_id": build::component_id(name, number),
        "overall": { "status": state::overall(covered, sca, violations).as_str(), "time": time },
        "details": {
            "sca": { "status": sca.as_str(), "time": time },
            "contextual_analysis": { "status": Status::NotSupported.as_str(), "time": time },
            "exposures": { "status": Status::NotScanned.as_str(), "time": time },
            "violations": { "status": violations.as_str(), "time": time },
        },
    })
}

/// One `components[]` entry of a build graph: an artifact's root component
/// named with its file extension, its own components nested.
pub fn member_node(a: &Located, components: &[ComponentView]) -> Value {
    let root = components.iter().find(|c| c.is_root);
    let short = root
        .map(|c| c.short_id.clone())
        .unwrap_or_else(|| a.path.rsplit('/').next().unwrap_or(&a.path).to_string());
    let nested: Vec<Value> = components
        .iter()
        .filter(|c| !c.is_root)
        .map(component_node)
        .collect();
    json!({
        "component_name": build::component_name(&short, &a.path),
        "component_id": short,
        "package_type": pkg_type_wire(&a.format),
        "components": nested,
    })
}

/// The `error_details` body of `details/build`.
pub fn error_details(code: u32, message: &str) -> Value {
    json!({ "error_details": { "error_code": code, "error_message": message } })
}

/// The added and removed issue ids between two builds.
pub fn diff_doc(source: &str, target: &str, from: &[IssueView], to: &[IssueView]) -> Value {
    let ids = |l: &[IssueView]| -> Vec<String> { l.iter().map(|i| i.issue_id.clone()).collect() };
    let (a, b) = (ids(from), ids(to));
    let added: Vec<&String> = b.iter().filter(|i| !a.contains(i)).collect();
    let removed: Vec<&String> = a.iter().filter(|i| !b.contains(i)).collect();
    json!({
        "source_component_id": source,
        "target_component_id": target,
        "added": { "security": added, "licenses": [], "operational_risks": [] },
        "removed": { "security": removed, "licenses": [], "operational_risks": [] },
    })
}

/// The `more_details_url` of a build scan.
pub fn details_url(headers: &HeaderMap, name: &str, number: &str) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost");
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    format!(
        "http://{host}/ui/scans-list/builds-scans/{}/scan-descendants/{}",
        enc(name),
        enc(number)
    )
}

// ---------------------------------------------------------------------------
// Reading a build
// ---------------------------------------------------------------------------

/// A published build with its scanned artifacts and their scan status.
struct Scanned {
    run: BuildRun,
    members: Vec<Located>,
    status: Status,
}

impl Scanned {
    fn sha256(&self) -> String {
        build::body_sha256(&self.run.body)
    }
}

/// The content of a build (or release bundle) whose scan is done.
pub(crate) struct Content {
    members: Vec<(Located, Vec<ComponentView>, Vec<IssueView>)>,
    components: Vec<ComponentView>,
    issues: Vec<IssueView>,
}

async fn scanned_build(state: &SharedState, name: &str, number: &str) -> XResult<Option<Scanned>> {
    let Some(run) = build::load(&state.db, name, number)
        .await
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let members = build::members(&state.db, &build::checksums(&run.body))
        .await
        .map_err(internal)?;
    let status = members_status(state, &members).await?;
    Ok(Some(Scanned {
        run,
        members,
        status,
    }))
}

/// The combined SCA status of a set of scanned artifacts (a build's or a
/// release bundle's).
pub(crate) async fn members_status(state: &SharedState, members: &[Located]) -> XResult<Status> {
    let ids: Vec<_> = members.iter().map(|m| m.id).collect();
    let runs = state::latest_runs(&state.db, &ids)
        .await
        .map_err(internal)?;
    let statuses: Vec<Status> = ids
        .iter()
        .map(|id| state::sca(runs.get(id).map(Vec::as_slice).unwrap_or_default()))
        .collect();
    Ok(build::combined(&statuses))
}

/// The issues and components of a scanned build's readable artifacts;
/// issues not read from the advisory feeds yet are enriched first.
async fn content(state: &SharedState, auth: &AuthExtension, b: &Scanned) -> XResult<Content> {
    members_content(state, auth, &b.members).await
}

/// The issues and components of the readable artifacts among `all`.
pub(crate) async fn members_content(
    state: &SharedState,
    auth: &AuthExtension,
    all: &[Located],
) -> XResult<Content> {
    let mut readable = Vec::new();
    for a in all {
        if scanned(state, auth, a).await? {
            readable.push(a.clone());
        }
    }
    let mut ids = Vec::new();
    for a in &readable {
        ids.extend(
            view::issues(&state.db, a.id)
                .await
                .map_err(internal)?
                .into_iter()
                .map(|i| i.issue_id),
        );
    }
    let enrich = findings::enrich_issues(&state.db, findings::shared_feeds(), &ids, 2);
    if let Ok(Err(e)) = tokio::time::timeout(ENRICH_BUDGET, enrich).await {
        tracing::warn!(error = %e, "compat xray build enrichment failed");
    }
    let mut members = Vec::new();
    for a in readable {
        let issues = view::issues(&state.db, a.id).await.map_err(internal)?;
        let comps = view::components(&state.db, a.id).await.map_err(internal)?;
        members.push((a, comps, issues));
    }
    let components = build::merge_components(members.iter().map(|m| m.1.clone()));
    let issues = build::merge_issues(members.iter().map(|m| m.2.clone()));
    Ok(Content {
        members,
        components,
        issues,
    })
}

/// The active watches covering build `name`.
async fn watches_of(state: &SharedState, name: &str) -> XResult<Vec<evaluate::ActiveWatch>> {
    Ok(evaluate::active_watches(&state.db)
        .await
        .map_err(internal)?
        .into_iter()
        .filter(|w| build::covers_build(&w.watch.resources, name))
        .collect())
}

/// The violations of `watches` on the build's artifacts.
pub(crate) async fn violations_of(
    state: &SharedState,
    c: &Content,
    watches: &[evaluate::ActiveWatch],
) -> XResult<Vec<Violation>> {
    if watches.is_empty() {
        return Ok(Vec::new());
    }
    let ignore = evaluate::ignore_rules(&state.db).await.map_err(internal)?;
    let op_risk = HashMap::new();
    let now = Utc::now();
    let mut out = Vec::new();
    for (a, comps, issues) in &c.members {
        let artifact = ArtifactRef {
            id: a.id,
            repo_key: a.repo_key.clone(),
            path: a.path.clone(),
        };
        for w in watches {
            out.extend(evaluate::evaluate(&Input {
                artifact: &artifact,
                issues,
                components: comps,
                op_risk: &op_risk,
                watch: &w.watch,
                policies: &w.policies,
                ignore_rules: &ignore,
                now,
            }));
        }
    }
    Ok(out)
}

/// Whether a covering watch has a rule with the fail-build action.
fn has_fail_build_rule(watches: &[evaluate::ActiveWatch]) -> bool {
    watches.iter().any(|w| {
        w.policies.iter().any(|p| {
            p.rules
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| r.pointer("/actions/fail_build").and_then(Value::as_bool) == Some(true))
        })
    })
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

fn respond(r: XResult<Response>) -> Response {
    r.unwrap_or_else(IntoResponse::into_response)
}

fn bad(msg: &str) -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, msg)
}

fn not_found(name: &str, number: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("Build {name} number {number} doesn't exist or isn't indexed in Xray"),
    )
}

async fn ci_start(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    body: Bytes,
) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            let (name, number) = (field(&body, "build_name"), field(&body, "build_number"));
            if let Some(m) = missing(name, number) {
                return Err(bad(m));
            }
            if !build_indexed(&state.db, name).await.map_err(internal)? {
                return Ok(Json(json!({ "info": not_indexed_info(name) })).into_response());
            }
            if scanned_build(&state, name, number).await?.is_none() {
                return Err(not_found(name, number));
            }
            Ok(Json(json!({ "info": in_progress_info(name) })).into_response())
        }
        .await,
    )
}

async fn ci_result(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    Path((name, number)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let vulns = flag(&query_pairs(query.as_deref()), "include_vulnerabilities");
    respond(scan_result(&state, &auth, &name, &number, vulns, &headers).await)
}

/// The result read of newer CLIs: `POST .../ci/build/scanResult` with the
/// same body as the start call.
async fn ci_scan_result(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let run = async {
        let body = parse_object(&body, BodyError::Request)?;
        let (name, number) = (field(&body, "build_name"), field(&body, "build_number"));
        if let Some(m) = missing(name, number) {
            return Err(bad(m));
        }
        let vulns = flag(&query_pairs(query.as_deref()), "include_vulnerabilities");
        scan_result(&state, &auth, name, number, vulns, &headers).await
    };
    respond(run.await)
}

/// The scan result `jf build-scan` polls: `pending` until every artifact's
/// scan is final, then the violations of the covering watches and, when
/// asked, the vulnerabilities.
async fn scan_result(
    state: &SharedState,
    auth: &AuthExtension,
    name: &str,
    number: &str,
    include_vulnerabilities: bool,
    headers: &HeaderMap,
) -> XResult<Response> {
    if !build_indexed(&state.db, name).await.map_err(internal)? {
        return Ok(Json(json!({ "info": not_indexed_info(name) })).into_response());
    }
    let b = scanned_build(state, name, number)
        .await?
        .ok_or_else(|| not_found(name, number))?;
    let mut m = Map::new();
    m.insert("build_name".into(), json!(name));
    m.insert("build_number".into(), json!(number));
    if !b.status.is_final() {
        m.insert("status".into(), json!("pending"));
        return Ok(Json(Value::Object(m)).into_response());
    }
    let c = content(state, auth, &b).await?;
    let watches = watches_of(state, name).await?;
    let found = violations_of(state, &c, &watches).await?;
    let root = build::component_id(name, number);
    let outcome = build::outcome(&root, &c.components, &c.issues);
    let ids: Vec<String> = c.issues.iter().map(|i| i.issue_id.clone()).collect();
    let rows = graph::issue_rows(&state.db, &ids).await.map_err(internal)?;
    let extra = graph::extras(&rows);
    let mut names: graph::WatchNames = HashMap::new();
    for w in &watches {
        let policies = w.policies.iter().map(|p| (p.id, p.name.clone())).collect();
        names.insert(w.watch.id, (w.watch.name.clone(), policies));
    }
    let r = Rendering {
        scan_id: uuid::Uuid::nil(),
        root: &root,
        outcome: &outcome,
        issues: &c.issues,
        extra: &extra,
        include_vulnerabilities: true,
        include_licenses: false,
        violations: Some((found.as_slice(), &names)),
    };
    let violations = graph::violations_doc(&r);
    let fail_build = violations
        .iter()
        .any(|v| v.get("fail_build").and_then(Value::as_bool) == Some(true));
    m.insert("status".into(), json!("completed"));
    m.insert(
        "more_details_url".into(),
        json!(details_url(headers, name, number)),
    );
    m.insert("fail_build".into(), json!(fail_build));
    m.insert("violations".into(), Value::Array(violations));
    if include_vulnerabilities {
        let v: Vec<Value> = c
            .issues
            .iter()
            .map(|i| graph::vulnerability_doc(&r, i))
            .collect();
        m.insert("vulnerabilities".into(), Value::Array(v));
    }
    if !has_fail_build_rule(&watches) {
        m.insert("info".into(), json!(build::NO_FAIL_BUILD));
    }
    Ok(Json(Value::Object(m)).into_response())
}

async fn build_status(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    body: Bytes,
) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            let (name, number) = (field(&body, "name"), field(&body, "number"));
            if name.is_empty() || number.is_empty() {
                return Err(bad(MANDATORY));
            }
            let b = scanned_build(&state, name, number)
                .await?
                .ok_or_else(|| not_found(name, number))?;
            let indexed = build_indexed(&state.db, name).await.map_err(internal)?;
            let sca = if indexed {
                b.status
            } else {
                Status::NotScanned
            };
            let covered = !watches_of(&state, name).await?.is_empty();
            Ok(Json(status_doc(name, number, sca, covered)).into_response())
        }
        .await,
    )
}

/// `build_name` and `build_number` of a query; `None` when either is
/// missing.
fn build_query(query: Option<&str>) -> Option<(String, String)> {
    let pairs = query_pairs(query);
    let get = |k: &str| {
        pairs
            .iter()
            .find(|(key, v)| key == k && !v.trim().is_empty())
            .map(|(_, v)| v.trim().to_string())
    };
    Some((get("build_name")?, get("build_number")?))
}

/// The summary of a scanned build; `202` with `errors[]` while scanning.
async fn summary(state: SharedState, auth: AuthExtension, query: Option<String>) -> Response {
    respond(
        async {
            let (name, number) = build_query(query.as_deref())
                .ok_or_else(|| bad("Missing build name or build number"))?;
            let b = scanned_build(&state, &name, &number)
                .await?
                .ok_or_else(|| not_found(&name, &number))?;
            if !b.status.is_final() {
                let doc = json!({ "errors": [{
                    "identifier": build::component_id(&name, &number),
                    "error": IN_PROGRESS,
                }]});
                return Ok((StatusCode::ACCEPTED, Json(doc)).into_response());
            }
            let c = content(&state, &auth, &b).await?;
            let path = build::wire_path(&name);
            let mut issues: Vec<Value> = Vec::new();
            let mut seen = Vec::new();
            for (_, comps, list) in &c.members {
                for i in list {
                    if !seen.contains(&i.issue_id) {
                        seen.push(i.issue_id.clone());
                        issues.push(issue_doc(i, &path, comps));
                    }
                }
            }
            Ok(Json(json!({
                "build": build_block(&name, &number, &b.sha256()),
                "issues": issues,
                "licenses": licenses_doc(&c.components),
                "operational_risks": [],
            }))
            .into_response())
        }
        .await,
    )
}

async fn summary_v1(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    RawQuery(query): RawQuery,
) -> Response {
    summary(state, auth, query).await
}

async fn summary_v2(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    RawQuery(query): RawQuery,
) -> Response {
    summary(state, auth, query).await
}

async fn details(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    RawQuery(query): RawQuery,
) -> Response {
    let run = async {
        let Some((name, number)) = build_query(query.as_deref()) else {
            return Ok((
                StatusCode::BAD_REQUEST,
                Json(error_details(4000, "Invalid input passed")),
            )
                .into_response());
        };
        let Some(b) = scanned_build(&state, &name, &number).await? else {
            return Ok((
                StatusCode::NOT_FOUND,
                Json(error_details(4004, "Build not found")),
            )
                .into_response());
        };
        let mut m = Map::new();
        m.insert("build_name".into(), json!(name));
        m.insert("build_number".into(), json!(number));
        if !b.status.is_final() {
            m.insert("is_scan_completed".into(), json!(false));
            m.extend(
                error_details(4005, "Processing Not Completed")
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            );
            return Ok(Json(Value::Object(m)).into_response());
        }
        let c = content(&state, &auth, &b).await?;
        let components: Vec<Value> = c
            .members
            .iter()
            .map(|(a, comps, issues)| {
                let mut node = member_node(a, comps);
                if let Some(o) = node.as_object_mut() {
                    o.insert("sha256".into(), json!(a.sha256));
                    o.insert(
                        "issues".into(),
                        json!(issues.iter().map(|i| &i.issue_id).collect::<Vec<_>>()),
                    );
                }
                node
            })
            .collect();
        m.insert("is_scan_completed".into(), json!(true));
        m.insert("components".into(), Value::Array(components));
        Ok::<_, XrayError>(Json(Value::Object(m)).into_response())
    };
    respond(run.await)
}

/// The scanned build a body names through `<prefix>build_name` and
/// `<prefix>build_number`.
async fn done_build(
    state: &SharedState,
    body: &Map<String, Value>,
    prefix: &str,
) -> XResult<(String, String, Scanned)> {
    let name = field(body, &format!("{prefix}build_name")).to_string();
    let number = field(body, &format!("{prefix}build_number")).to_string();
    if let Some(m) = missing(&name, &number) {
        return Err(bad(m));
    }
    let b = scanned_build(state, &name, &number)
        .await?
        .filter(|b| b.status.is_final())
        .ok_or_else(|| not_found(&name, &number))?;
    Ok((name, number, b))
}

async fn dependency_graph(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    body: Bytes,
) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            let (name, number, b) = done_build(&state, &body, "").await?;
            let c = content(&state, &auth, &b).await?;
            let components: Vec<Value> = c
                .members
                .iter()
                .map(|(a, comps, _)| member_node(a, comps))
                .collect();
            Ok(Json(json!({
                "build": build_block(&name, &number, &b.sha256()),
                "components": components,
            }))
            .into_response())
        }
        .await,
    )
}

async fn delta(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    body: Bytes,
) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            if field(&body, "source_build_name").is_empty()
                || field(&body, "target_build_name").is_empty()
            {
                return Err(bad(MISSING_NAME));
            }
            let (sn, sv, s) = done_build(&state, &body, "source_").await?;
            let (tn, tv, t) = done_build(&state, &body, "target_").await?;
            let side = |n: &str, v: &str, b: &Scanned| {
                let mut m = build_block(n, v, &b.sha256());
                m.insert("cpes".into(), json!([]));
                Value::Object(m)
            };
            Ok(Json(json!({
                "source_build": side(&sn, &sv, &s),
                "target_build": side(&tn, &tv, &t),
            }))
            .into_response())
        }
        .await,
    )
}

/// `build://<name>:<number>` split at its last colon.
fn split_build_id(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("build://").unwrap_or(id);
    rest.rsplit_once(':')
        .filter(|(n, v)| !n.is_empty() && !v.is_empty())
}

async fn diff(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    body: Bytes,
) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            let (src, dst) = (
                field(&body, "source_component_id"),
                field(&body, "target_component_id"),
            );
            if src.is_empty() || dst.is_empty() {
                return Err(bad(DIFF_IDS));
            }
            let mut sides = Vec::new();
            for id in [src, dst] {
                let (n, v) = split_build_id(id).ok_or_else(|| bad(DIFF_IDS))?;
                let b = scanned_build(&state, n, v)
                    .await?
                    .filter(|b| b.status.is_final())
                    .ok_or_else(|| not_found(n, v))?;
                sides.push(content(&state, &auth, &b).await?.issues);
            }
            Ok(Json(diff_doc(src, dst, &sides[0], &sides[1])).into_response())
        }
        .await,
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn located() -> Located {
        Located {
            id: Uuid::nil(),
            repo_key: "r".into(),
            path: "lodash/-/lodash-4.17.15.tgz".into(),
            sha256: "a".repeat(64),
            format: "npm".into(),
        }
    }

    fn comp(id: &str, root: bool) -> ComponentView {
        ComponentView {
            component_id: format!("npm://{id}"),
            short_id: id.into(),
            pkg_type: "npm".into(),
            licenses: vec!["MIT".into()],
            is_root: root,
            path: None,
        }
    }

    #[test]
    fn texts() {
        assert_eq!(in_progress_info("b"), "Scan of build b is in progress");
        assert_eq!(
            not_indexed_info("b"),
            "Build b is not selected for indexing"
        );
        assert_eq!(missing("", "1"), Some(MISSING_NAME));
        assert_eq!(missing("b", ""), Some(MISSING_NUMBER));
        assert_eq!(missing("b", "1"), None);
    }

    #[test]
    fn build_block_shape() {
        let b = Value::Object(build_block("b", "7", "abc"));
        assert_eq!(
            b,
            json!({"name":"b","path":"default/builds/b","pkg_type":"Build","sha256":"abc","component_id":"b:7"})
        );
    }

    #[test]
    fn status_doc_names_the_build() {
        let d = status_doc("b", "1", Status::Done, false);
        assert_eq!(d["component_id"], "build://b:1");
        assert_eq!(d["overall"]["status"], "DONE");
        assert_eq!(d["details"]["violations"]["status"], "NOT_SCANNED");
        let d = status_doc("b", "1", Status::Scanning, true);
        assert_eq!(d["overall"]["status"], "SCANNING");
        assert_eq!(d["details"]["violations"]["status"], "PENDING");
        let d = status_doc("b", "1", Status::Done, true);
        assert_eq!(d["overall"]["status"], "DONE");
    }

    #[test]
    fn member_nodes_name_the_root_with_its_extension() {
        let n = member_node(
            &located(),
            &[comp("lodash:4.17.15", true), comp("dep:1", false)],
        );
        assert_eq!(n["component_name"], "lodash:4.17.15.tgz");
        assert_eq!(n["component_id"], "lodash:4.17.15");
        assert_eq!(n["package_type"], "Npm");
        assert_eq!(n["components"][0]["component_id"], "dep:1");
        let n = member_node(&located(), &[]);
        assert_eq!(n["component_id"], "lodash-4.17.15.tgz");
    }

    #[test]
    fn error_details_and_ids() {
        assert_eq!(
            error_details(4000, "Invalid input passed"),
            json!({"error_details":{"error_code":4000,"error_message":"Invalid input passed"}})
        );
        assert_eq!(split_build_id("build://a:b:1"), Some(("a:b", "1")));
        assert_eq!(split_build_id("x:2"), Some(("x", "2")));
        assert_eq!(split_build_id("build://nocolon"), None);
        assert_eq!(
            build_query(Some("build_name=a%20b&build_number=1")),
            Some(("a b".into(), "1".into()))
        );
        assert_eq!(build_query(Some("build_name=a")), None);
        assert_eq!(build_query(None), None);
    }

    #[test]
    fn details_url_uses_the_host() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "x:8080".parse().unwrap());
        assert_eq!(
            details_url(&h, "a b", "1"),
            "http://x:8080/ui/scans-list/builds-scans/a+b/scan-descendants/1"
        );
    }

    #[test]
    fn fail_build_rules_are_found() {
        use crate::compat::xray::policy_model::Policy;
        let policy = |rules: Value| Policy {
            id: Uuid::nil(),
            name: "p".into(),
            project_key: None,
            policy_type: "security".into(),
            description: None,
            rules,
            author: String::new(),
            created_at: Utc::now(),
            modified_at: Utc::now(),
        };
        let w = |rules: Value| evaluate::ActiveWatch {
            watch: evaluate::WatchRef {
                id: Uuid::nil(),
                name: "w".into(),
                resources: json!([]),
            },
            policies: vec![policy(rules)],
        };
        assert!(!has_fail_build_rule(&[]));
        assert!(!has_fail_build_rule(&[w(json!([{"actions":{}}]))]));
        assert!(has_fail_build_rule(&[w(
            json!([{"actions":{"fail_build":true}}])
        )]));
    }

    #[test]
    fn diff_lists_added_and_removed_issues() {
        let mk = |id: &str| IssueView {
            issue_id: id.into(),
            issue_key: id.into(),
            aliases: vec![],
            provider: "OSV".into(),
            issue_type: "security".into(),
            severity: "High".into(),
            summary: String::new(),
            description: String::new(),
            cvss_v2_vector: None,
            cvss_v2_score: None,
            cvss_v3_vector: None,
            cvss_v3_score: None,
            cvss_v4_vector: None,
            cwe: vec![],
            published: None,
            created_at: Utc::now(),
            components: vec![],
            fixed_versions: vec![],
        };
        let d = diff_doc(
            "build://a:1",
            "build://a:2",
            &[mk("X1"), mk("X2")],
            &[mk("X2"), mk("X3")],
        );
        assert_eq!(d["added"]["security"], json!(["X3"]));
        assert_eq!(d["removed"]["security"], json!(["X1"]));
    }
}
