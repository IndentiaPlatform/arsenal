//! `/artifactory/api/terraform/...` (compat/PLAN-core.md task 6.1).
//!
//! * `remote/v2/...`: the Terraform remote state backend (the TFE v2 subset
//!   the `remote` backend speaks). A `terraformbackend` repository is the
//!   organization; a workspace is a row of `compat_terraform_workspaces`
//!   (with its lock) and its state the repository file
//!   `workspaces/<name>/state.latest.json`, written and read through the
//!   compat content path so permissions, checksums and storage stay the
//!   repository's own (REQ-AF-STORAGE-027). Workspace management in both id
//!   forms (`organizations/<b>/workspaces[/<w>]` and
//!   `workspaces/<b>__<w>/workspaces[/<w>]`: create, read, list, rename,
//!   delete) and the entitlement set are served here too (REQ-ACCESS-107);
//!   the organisation-scoped state routes are registered but answer `404`,
//!   as on the original. A plain `OPTIONS` lists a route's methods. This
//!   module is the only owner of the backend and of its workspace table
//!   (migration 1210 folded access's `compat_pf_tf_workspaces` and formats'
//!   `compat_fmt_tf_workspaces` into it).
//! * `<repo>/v1/modules[...]`: the repository-scoped module registry over the
//!   files of a module repository laid out `<ns>/<name>/<provider>/<version>.zip`
//!   (REQ-AF-STORAGE-028, REQ-AF-SEARCH-036).
//!
//! Every other path under `api/terraform/` is `404`, as on the original.

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use base64::Engine as _;
use chrono::{DateTime, SecondsFormat, Utc};
use md5::Digest as _;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAuthState;
use crate::compat::content::deploy::CloneParts;
use crate::compat::error::ArtifactoryError;

/// Largest state file a `state-versions` upload may carry.
const STATE_CAP: usize = 256 * 1024 * 1024;
/// Page size of a module listing or search without (or with a zero) `limit`.
const DEFAULT_LIMIT: usize = 100;
/// The id of the one state version a workspace keeps.
const STATE_ID: &str = "state.latest";

// ------------------------------------------------------------------ routes --

/// A workspace action under `workspaces/<id>/actions/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Lock,
    Unlock,
    ForceUnlock,
}

/// What a path under `api/terraform/` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Ping,
    WorkspaceList {
        org: String,
    },
    WorkspaceCreate {
        org: String,
    },
    WorkspaceGet {
        org: String,
        name: String,
    },
    WorkspaceDelete {
        org: String,
        name: String,
    },
    /// `PATCH` of a workspace: a new `data.attributes.name` renames it.
    WorkspaceRename {
        org: String,
        name: String,
    },
    /// `GET organizations/<b>`: the organisation document.
    Organization {
        org: String,
    },
    /// `GET workspaces/<b>__<w>/current-state-version-outputs`.
    CurrentOutputs {
        org: String,
        name: String,
    },
    /// `GET workspaces/<b>__<w>/workspaces`: every workspace of the backend.
    WorkspaceListAll {
        org: String,
    },
    /// An organisation-scoped state route: registered, `404` as on the
    /// original (whatever the backend, so no existence oracle).
    OrgState,
    Entitlements {
        org: String,
    },
    Act {
        org: String,
        name: String,
        action: Action,
    },
    StateCreate {
        org: String,
        name: String,
    },
    CurrentState {
        org: String,
        name: String,
    },
    StateList {
        org: String,
        name: String,
    },
    StateDownload {
        org: String,
        name: String,
    },
    ModuleSearch {
        repo: String,
    },
    ModuleList {
        repo: String,
        ns: Option<String>,
        name: Option<String>,
    },
    ModuleLatest {
        repo: String,
        coords: Coords,
    },
    ModuleVersions {
        repo: String,
        coords: Coords,
    },
    ModuleDownload {
        repo: String,
        coords: Coords,
        version: String,
    },
    ModuleArchive {
        repo: String,
        path: String,
    },
}

/// `<namespace>/<name>/<provider>` of a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coords {
    pub ns: String,
    pub name: String,
    pub provider: String,
}

impl Coords {
    fn new(ns: &str, name: &str, provider: &str) -> Self {
        Self {
            ns: ns.to_string(),
            name: name.to_string(),
            provider: provider.to_string(),
        }
    }

    fn id(&self) -> String {
        format!("{}/{}/{}", self.ns, self.name, self.provider)
    }
}

/// `<org>__<name>`, the workspace id form.
pub fn split_workspace_id(id: &str) -> Option<(String, String)> {
    // Workspace names hold no `__` ([`valid_workspace_name`]), so the last
    // one separates them from an organisation (repository key) that may.
    let (org, name) = id.rsplit_once("__")?;
    (!org.is_empty() && !name.is_empty()).then(|| (org.to_string(), name.to_string()))
}

/// The route of `rest` (the path after `api/terraform/`, percent-decoded
/// segments), or `None` when the original answers `404`.
pub fn parse(method: &Method, rest: &str) -> Option<Route> {
    let segs: Vec<String> = rest
        .trim_end_matches('/')
        .split('/')
        .map(|s| {
            urlencoding::decode(s)
                .map(|d| d.into_owned())
                .unwrap_or_else(|_| s.to_string())
        })
        .collect();
    let s: Vec<&str> = segs.iter().map(String::as_str).collect();
    let get = *method == Method::GET || *method == Method::HEAD;
    match s.as_slice() {
        ["remote", "v2", tail @ ..] => parse_backend(tail, method),
        [repo, "v1", "modules", tail @ ..] if get && *repo != "remote" && *repo != "v1" => {
            parse_modules(repo, tail)
        }
        _ => None,
    }
}

fn parse_backend(s: &[&str], method: &Method) -> Option<Route> {
    let get = *method == Method::GET || *method == Method::HEAD;
    let post = *method == Method::POST;
    let delete = *method == Method::DELETE;
    let patch = *method == Method::PATCH;
    let put = *method == Method::PUT;
    let ws = |id: &str| split_workspace_id(id);
    let o = |x: &str| x.to_string();
    Some(match s {
        ["ping"] if get => Route::Ping,
        ["organizations", org] if get => Route::Organization { org: o(org) },
        ["workspaces", id, "current-state-version-outputs"] if get => {
            let (org, name) = ws(id)?;
            Route::CurrentOutputs { org, name }
        }
        ["organizations", _, "current-state-version" | "state-list"] if get => Route::OrgState,
        ["organizations", _, "actions", _] if post => Route::OrgState,
        ["organizations", _, "state-versions"] if post => Route::OrgState,
        ["organizations", _, "state-versions", _] if put => Route::OrgState,
        ["organizations", _, st, "state-download"] if get && *st != "workspaces" => Route::OrgState,
        ["organizations", org, "workspaces"] if get => Route::WorkspaceList { org: o(org) },
        ["organizations", org, "workspaces"] if post => Route::WorkspaceCreate { org: o(org) },
        ["organizations", org, "workspaces", name] if get => Route::WorkspaceGet {
            org: o(org),
            name: o(name),
        },
        ["organizations", org, "workspaces", name] if delete => Route::WorkspaceDelete {
            org: o(org),
            name: o(name),
        },
        ["organizations", org, "workspaces", name] if patch => Route::WorkspaceRename {
            org: o(org),
            name: o(name),
        },
        ["workspaces", id, "workspaces"] if get => Route::WorkspaceListAll { org: ws(id)?.0 },
        ["workspaces", id, "workspaces"] if post => Route::WorkspaceCreate { org: ws(id)?.0 },
        ["workspaces", id, "workspaces", name] => {
            let (org, name) = (ws(id)?.0, o(name));
            if get {
                Route::WorkspaceGet { org, name }
            } else if patch {
                Route::WorkspaceRename { org, name }
            } else if delete {
                Route::WorkspaceDelete { org, name }
            } else {
                return None;
            }
        }
        ["organizations", org, "entitlement-set"] if get => Route::Entitlements { org: o(org) },
        ["workspaces", id] if get => {
            let (org, name) = ws(id)?;
            Route::WorkspaceGet { org, name }
        }
        ["workspaces", id, "entitlement-set"] if get => Route::Entitlements { org: ws(id)?.0 },
        ["workspaces", id, "actions", a] if post => {
            let (org, name) = ws(id)?;
            let action = match *a {
                "lock" => Action::Lock,
                "unlock" => Action::Unlock,
                "force-unlock" => Action::ForceUnlock,
                _ => return None,
            };
            Route::Act { org, name, action }
        }
        ["workspaces", id, "state-versions"] if post => {
            let (org, name) = ws(id)?;
            Route::StateCreate { org, name }
        }
        ["workspaces", id, "current-state-version"] if get => {
            let (org, name) = ws(id)?;
            Route::CurrentState { org, name }
        }
        ["workspaces", id, "state-list"] if get => {
            let (org, name) = ws(id)?;
            Route::StateList { org, name }
        }
        ["workspaces", id, STATE_ID, "state-download"] if get => {
            let (org, name) = ws(id)?;
            Route::StateDownload { org, name }
        }
        ["state-versions", sv] if get => {
            let id = sv.strip_suffix(&format!("__{STATE_ID}"))?;
            let (org, name) = ws(id)?;
            Route::CurrentState { org, name }
        }
        _ => return None,
    })
}

fn parse_modules(repo: &str, s: &[&str]) -> Option<Route> {
    let repo = repo.to_string();
    let some = |x: &str| Some(x.to_string());
    Some(match s {
        [] => Route::ModuleList {
            repo,
            ns: None,
            name: None,
        },
        ["search"] => Route::ModuleSearch { repo },
        ["download", ns, name, provider, file] if module_file(file).is_some() => {
            Route::ModuleArchive {
                repo,
                path: format!("{ns}/{name}/{provider}/{file}"),
            }
        }
        [ns] => Route::ModuleList {
            repo,
            ns: some(ns),
            name: None,
        },
        [ns, name] => Route::ModuleList {
            repo,
            ns: some(ns),
            name: some(name),
        },
        [ns, name, provider] => Route::ModuleLatest {
            repo,
            coords: Coords::new(ns, name, provider),
        },
        [ns, name, provider, "versions"] => Route::ModuleVersions {
            repo,
            coords: Coords::new(ns, name, provider),
        },
        [ns, name, provider, version, "download"] => Route::ModuleDownload {
            repo,
            coords: Coords::new(ns, name, provider),
            version: version.to_string(),
        },
        _ => return None,
    })
}

// ---------------------------------------------------------- module files --

/// The version a module archive file name carries (`1.0.0.zip` → `1.0.0`).
pub fn module_file(file: &str) -> Option<&str> {
    [".zip", ".tar.gz", ".tgz"]
        .iter()
        .find_map(|ext| file.strip_suffix(ext))
        .filter(|v| !v.is_empty())
}

/// One module version stored as `<ns>/<name>/<provider>/<version>.<ext>`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleFile {
    pub coords: Coords,
    pub version: String,
    pub path: String,
    pub published: DateTime<Utc>,
}

/// The module version a repository path holds, if it is laid out as one.
pub fn parse_module_path(path: &str, published: DateTime<Utc>) -> Option<ModuleFile> {
    let path = path.trim_matches('/');
    match path.split('/').collect::<Vec<_>>().as_slice() {
        [ns, name, provider, file] if ![ns, name, provider].iter().any(|s| s.is_empty()) => {
            Some(ModuleFile {
                coords: Coords::new(ns, name, provider),
                version: module_file(file)?.to_string(),
                path: path.to_string(),
                published,
            })
        }
        _ => None,
    }
}

/// Version order: SemVer precedence where both parse, else text.
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let p = |v: &str| semver::Version::parse(v.trim_start_matches('v')).ok();
    match (p(a), p(b)) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(|| a.cmp(b)),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (None, None) => a.cmp(b),
    }
}

/// The search and listing query parameters.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModuleQuery {
    pub q: Option<String>,
    pub namespace: Option<String>,
    pub provider: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

impl ModuleQuery {
    pub fn parse(query: Option<&str>) -> Self {
        let mut out = Self {
            limit: DEFAULT_LIMIT,
            ..Default::default()
        };
        for (k, v) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            let v = v.into_owned();
            match k.as_ref() {
                "q" if !v.is_empty() => out.q = Some(v),
                "namespace" if !v.is_empty() => out.namespace = Some(v),
                "provider" if !v.is_empty() => out.provider = Some(v),
                "limit" => {
                    out.limit = v
                        .parse::<usize>()
                        .ok()
                        .filter(|l| *l > 0)
                        .unwrap_or(DEFAULT_LIMIT)
                }
                "offset" => out.offset = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        out
    }

    fn admits(&self, m: &ModuleFile) -> bool {
        self.q
            .as_ref()
            .is_none_or(|q| m.coords.name.contains(q.as_str()))
            && self.namespace.as_ref().is_none_or(|n| *n == m.coords.ns)
            && self
                .provider
                .as_ref()
                .is_none_or(|p| *p == m.coords.provider)
    }
}

fn module_entry(m: &ModuleFile) -> Value {
    json!({
        "id": m.coords.id(),
        "owner": "",
        "namespace": m.coords.ns,
        "name": m.coords.name,
        "version": m.version,
        "tag": m.version,
        "provider": m.coords.provider,
        "description": "",
        "source": "",
        "published_at": m.published.to_rfc3339_opts(SecondsFormat::Millis, true),
        "downloads": 0,
        "verified": false,
    })
}

/// One page of `entries` with the registry's `meta` block.
pub fn page(entries: Vec<Value>, q: &ModuleQuery) -> Value {
    let shown: Vec<Value> = entries.into_iter().skip(q.offset).take(q.limit).collect();
    json!({
        "meta": {
            "limit": q.limit,
            "current_offset": q.offset,
            "next_offset": q.offset + shown.len(),
            "prev_offset": q.offset.saturating_sub(q.limit),
        },
        "modules": shown,
    })
}

/// `modules/search`: every version that matches, in path order.
pub fn search_body(files: &[ModuleFile], q: &ModuleQuery) -> Value {
    page(
        files
            .iter()
            .filter(|m| q.admits(m))
            .map(module_entry)
            .collect(),
        q,
    )
}

/// The highest version of each module, in coordinate order.
pub fn latest_per_module(files: &[ModuleFile]) -> Vec<&ModuleFile> {
    let mut best: std::collections::BTreeMap<String, &ModuleFile> = Default::default();
    for m in files {
        let e = best.entry(m.coords.id()).or_insert(m);
        if version_cmp(&m.version, &e.version).is_gt() {
            *e = m;
        }
    }
    best.into_values().collect()
}

/// `modules[/<ns>[/<name>]]`: the latest version of each module there.
pub fn list_body(
    files: &[ModuleFile],
    ns: Option<&str>,
    name: Option<&str>,
    q: &ModuleQuery,
) -> Value {
    let entries = latest_per_module(files)
        .into_iter()
        .filter(|m| ns.is_none_or(|n| n == m.coords.ns) && name.is_none_or(|n| n == m.coords.name))
        .filter(|m| q.admits(m))
        .map(module_entry)
        .collect();
    page(entries, q)
}

/// The versions of `coords`, ascending.
pub fn versions_of<'a>(files: &'a [ModuleFile], coords: &Coords) -> Vec<&'a ModuleFile> {
    let mut v: Vec<&ModuleFile> = files.iter().filter(|m| m.coords == *coords).collect();
    v.sort_by(|a, b| version_cmp(&a.version, &b.version));
    v
}

pub fn versions_body(coords: &Coords, versions: &[&ModuleFile]) -> Value {
    let list: Vec<Value> = versions
        .iter()
        .map(|m| json!({"version": m.version, "submodules": [], "root": {"providers": [], "dependencies": []}}))
        .collect();
    json!({"modules": [{"source": coords.id(), "versions": list}]})
}

// --------------------------------------------------------- state backend --

/// Workspace names the backend accepts (they become a storage path).
pub fn valid_workspace_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 90
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !name.starts_with('.')
        && !name.contains("__")
}

/// The repository path of a workspace's state.
pub fn state_path(name: &str) -> String {
    format!("workspaces/{name}/{STATE_ID}.json")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    pub org: String,
    pub name: String,
    pub locked: bool,
    pub created: DateTime<Utc>,
}

pub fn workspace_body(w: &Workspace) -> Value {
    json!({"data": {
        "id": format!("{}__{}", w.org, w.name),
        "type": "workspaces",
        "attributes": {
            "name": w.name,
            "locked": w.locked,
            "created-at": w.created.to_rfc3339_opts(SecondsFormat::Millis, true),
            "execution-mode": "local",
            "operations": false,
            "terraform-version": "",
            "actions": {"is-destroyable": true},
            "permissions": {
                "can-update": true,
                "can-destroy": true,
                "can-queue-run": false,
                "can-read-state-versions": true,
                "can-create-state-versions": true,
                "can-lock": true,
                "can-unlock": true,
                "can-force-unlock": true,
                "can-read-settings": true,
            },
        },
        "relationships": {"organization": {"data": {"id": w.org, "type": "organizations"}}},
    }})
}

/// What a state file says about itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StateInfo {
    pub serial: i64,
    pub lineage: String,
    pub md5: String,
    pub size: usize,
}

impl StateInfo {
    pub fn of(bytes: &[u8]) -> Self {
        let v: Value = serde_json::from_slice(bytes).unwrap_or(Value::Null);
        Self {
            serial: v["serial"].as_i64().unwrap_or(0),
            lineage: v["lineage"].as_str().unwrap_or_default().to_string(),
            md5: hex::encode(md5::Md5::digest(bytes)),
            size: bytes.len(),
        }
    }
}

pub fn state_version_body(base: &str, org: &str, name: &str, info: &StateInfo) -> Value {
    let ws = format!("{org}__{name}");
    json!({"data": {
        "id": STATE_ID,
        "type": "state-versions",
        "attributes": {
            "serial": info.serial,
            "lineage": info.lineage,
            "md5": info.md5,
            "size": info.size,
            "status": "finalized",
            "hosted-state-download-url":
                format!("{base}/api/terraform/remote/v2/workspaces/{ws}/{STATE_ID}/state-download"),
        },
        "relationships": {"workspace": {"data": {"id": ws, "type": "workspaces"}}},
    }})
}

pub fn state_list_body(org: &str, name: &str, info: Option<&StateInfo>) -> Value {
    let states: Vec<Value> = info
        .map(|i| {
            vec![json!({
                "id": STATE_ID,
                "path": state_path(name),
                "serial": i.serial,
                "lineage": i.lineage,
                "md5": i.md5,
                "size": i.size,
            })]
        })
        .unwrap_or_default();
    json!({"data": {"organization": org, "workspaceName": name, "states": states}})
}

/// The `current-state-version-outputs` list of a state document; a
/// sensitive output's value is withheld.
pub fn outputs_body(state: &Value) -> Value {
    let data: Vec<Value> = state
        .get("outputs")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(name, out)| {
            let sensitive = out.get("sensitive").and_then(Value::as_bool) == Some(true);
            let kind = out.get("type").cloned().unwrap_or(Value::Null);
            json!({
                "id": format!("wsout-{name}"),
                "type": "state-version-outputs",
                "attributes": {
                    "name": name,
                    "sensitive": sensitive,
                    "type": kind,
                    "detailed-type": kind,
                    "value": if sensitive { Value::Null } else {
                        out.get("value").cloned().unwrap_or(Value::Null)
                    },
                },
            })
        })
        .collect();
    json!({ "data": data })
}

/// Whether a backend repository's config asks for encrypted states
/// (`encryptStates`, on unless set to `false`).
pub fn encrypts_states(config: &Value) -> bool {
    config
        .get("encryptStates")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// The server-key cipher of encrypted states.
fn cipher(state: &SharedState) -> crate::services::encryption::CredentialEncryption {
    crate::services::encryption::CredentialEncryption::from_passphrase(&state.config.jwt_secret)
}

/// A stored state as plain bytes: decrypted when it is a ciphertext of the
/// server key, else as stored (a backend without `encryptStates`, or a
/// state stored before the flag was on).
pub fn plain_state(
    cipher: &crate::services::encryption::CredentialEncryption,
    stored: Vec<u8>,
) -> Vec<u8> {
    cipher.decrypt(&stored).unwrap_or(stored)
}

/// The state a `state-versions` body carries, checked against its `md5`.
pub fn uploaded_state(body: &[u8]) -> Result<Vec<u8>, String> {
    let v: Value = serde_json::from_slice(body).map_err(|_| "Invalid JSON body".to_string())?;
    let attrs = &v["data"]["attributes"];
    let b64 = attrs["state"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("State content is missing")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|_| "State content is not valid base64".to_string())?;
    if let Some(md5) = attrs["md5"].as_str() {
        if !md5.eq_ignore_ascii_case(&hex::encode(md5::Md5::digest(&bytes))) {
            return Err("State md5 does not match its content".into());
        }
    }
    Ok(bytes)
}

// ----------------------------------------------------------------- serve --

/// What a backend write needs: the token scope and the repository action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    Write,
    Delete,
}

impl Need {
    fn scope_and_action(self) -> (&'static str, &'static str) {
        match self {
            Need::Write => ("write:artifacts", "write"),
            Need::Delete => ("delete:artifacts", "delete"),
        }
    }
}

/// The methods `rest` is registered for (`HEAD` goes with `GET`).
pub fn allowed(rest: &str) -> Vec<&'static str> {
    [
        (Method::GET, "GET"),
        (Method::HEAD, "HEAD"),
        (Method::POST, "POST"),
        (Method::PUT, "PUT"),
        (Method::PATCH, "PATCH"),
        (Method::DELETE, "DELETE"),
    ]
    .into_iter()
    .filter(|(m, _)| parse(m, rest).is_some())
    .map(|(_, n)| n)
    .collect()
}

fn not_found() -> Response {
    ArtifactoryError::not_found("Not found").into_response()
}

fn organization_not_found(org: &str) -> Response {
    json_response(
        StatusCode::NOT_FOUND,
        json!({"errors": [{
            "status": "404", "title": "Not Found",
            "detail": format!("organization {org} not found"),
        }]}),
    )
}

fn json_response(status: StatusCode, body: Value) -> Response {
    let mut r = (status, axum::Json(body)).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.api+json"),
    );
    r
}

/// `/artifactory/api/terraform/<rest>`.
pub async fn serve(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    mut request: Request,
    rest: &str,
) -> Response {
    let user = match crate::compat::builds::caller(auth, &mut request).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    if request.method() == Method::OPTIONS {
        // A plain `OPTIONS` on a registered route: `200` + `Allow`.
        let methods = allowed(rest);
        if methods.is_empty() {
            return not_found();
        }
        return match HeaderValue::from_str(&methods.join(", ")) {
            Ok(v) => (StatusCode::OK, [(header::ALLOW, v)]).into_response(),
            Err(_) => not_found(),
        };
    }
    let Some(route) = parse(request.method(), rest) else {
        return not_found();
    };
    let ctx = Ctx {
        state,
        auth,
        native,
        user,
    };
    ctx.run(route, request).await.unwrap_or_else(|r| r)
}

struct Ctx<'a> {
    state: &'a SharedState,
    auth: &'a CompatAuthState,
    native: Router,
    user: AuthExtension,
}

type Res<T> = Result<T, Response>;

fn db_err(e: arsenal_store::Error) -> Response {
    tracing::error!(error = %e, "terraform compat query failed");
    ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response()
}

impl Ctx<'_> {
    async fn run(&self, route: Route, request: Request) -> Res<Response> {
        let base =
            crate::compat::repos::handlers::artifactory_base(request.headers(), request.uri());
        let query = request.uri().query().map(str::to_string);
        Ok(match route {
            Route::Ping => {
                // go-tfe reads the API version off the ping (the `remote`
                // backend's compatibility check).
                let mut r = json_response(StatusCode::OK, json!({}));
                r.headers_mut()
                    .insert("TFP-API-Version", HeaderValue::from_static("2.5"));
                r.headers_mut()
                    .insert("TFP-AppName", HeaderValue::from_static("Artifactory"));
                r
            }
            Route::Organization { org } => {
                if let Err(refused) = self.backend(&org, false).await {
                    // An unknown and an unreadable organization answer alike,
                    // in the JSON:API form a Terraform client reads.
                    return Err(if refused.status() == StatusCode::NOT_FOUND {
                        organization_not_found(&org)
                    } else {
                        refused
                    });
                }
                json_response(
                    StatusCode::OK,
                    json!({"data": {"id": org, "type": "organizations", "attributes": {"name": org}}}),
                )
            }
            Route::CurrentOutputs { org, name } => {
                let id = self.backend(&org, false).await?;
                self.workspace(id, &org, &name).await?;
                let (parts, _) = request.into_parts();
                let bytes = self
                    .state_bytes(&parts, &org, &name)
                    .await?
                    .ok_or_else(not_found)?;
                let doc: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                json_response(StatusCode::OK, outputs_body(&doc))
            }
            Route::WorkspaceList { org } => {
                self.backend(&org, false).await?;
                // The original lists no workspace here (observed 2026-11-23).
                json_response(
                    StatusCode::OK,
                    json!({"data": [], "meta": {"pagination": {"current-page": 1, "total-pages": 1, "total-count": 0}}}),
                )
            }
            Route::WorkspaceCreate { org } => {
                let id = self.backend(&org, true).await?;
                let body = read_all(request.into_body(), 1024 * 1024).await?;
                let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let name = v["data"]["attributes"]["name"].as_str().unwrap_or_default();
                if !valid_workspace_name(name) {
                    return Err(ArtifactoryError::bad_request(format!(
                        "Invalid workspace name '{name}'"
                    ))
                    .into_response());
                }
                let inserted = arsenal_store::query(
                    "INSERT INTO compat_terraform_workspaces (repository_id, name) VALUES ($1, $2) \
                     ON CONFLICT DO NOTHING",
                )
                .bind(id)
                .bind(name)
                .execute(&self.state.db)
                .await
                .map_err(db_err)?
                .rows_affected();
                if inserted == 0 {
                    return Err(ArtifactoryError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        format!("Workspace '{name}' already exists"),
                    )
                    .into_response());
                }
                let w = self.workspace(id, &org, name).await?;
                json_response(StatusCode::CREATED, workspace_body(&w))
            }
            Route::WorkspaceGet { org, name } => {
                let id = self.backend(&org, false).await?;
                json_response(
                    StatusCode::OK,
                    workspace_body(&self.workspace(id, &org, &name).await?),
                )
            }
            Route::WorkspaceDelete { org, name } => {
                let id = self.backend_for(&org, Some(Need::Delete)).await?;
                self.workspace(id, &org, &name).await?;
                // A locked workspace is not deleted (M2 of the wave-core review).
                let gone = arsenal_store::query(
                    "DELETE FROM compat_terraform_workspaces \
                     WHERE repository_id = $1 AND name = $2 AND NOT locked",
                )
                .bind(id)
                .bind(&name)
                .execute(&self.state.db)
                .await
                .map_err(db_err)?
                .rows_affected();
                if gone == 0 {
                    return Err(ArtifactoryError::new(
                        StatusCode::CONFLICT,
                        format!("Workspace '{name}' is locked"),
                    )
                    .into_response());
                }
                // Its state goes with it, so a workspace created again under
                // the same name starts empty.
                let (parts, _) = request.into_parts();
                let del = internal(
                    &parts,
                    Method::DELETE,
                    &org,
                    &state_path(&name),
                    Body::empty(),
                );
                let r = self.content(del, &org, &state_path(&name)).await;
                if !r.status().is_success() && r.status() != StatusCode::NOT_FOUND {
                    tracing::warn!(status = %r.status(), "terraform state of a deleted workspace kept");
                }
                StatusCode::NO_CONTENT.into_response()
            }
            Route::WorkspaceListAll { org } => {
                let id = self.backend(&org, false).await?;
                let rows = arsenal_store::query_as::<_, (String, bool, DateTime<Utc>)>(
                    "SELECT name, locked, created_at FROM compat_terraform_workspaces \
                     WHERE repository_id = $1 ORDER BY name",
                )
                .bind(id)
                .fetch_all(&self.state.db)
                .await
                .map_err(db_err)?;
                let data: Vec<Value> = rows
                    .into_iter()
                    .map(|(name, locked, created)| {
                        workspace_body(&Workspace {
                            org: org.clone(),
                            name,
                            locked,
                            created,
                        })["data"]
                            .take()
                    })
                    .collect();
                json_response(StatusCode::OK, json!({ "data": data }))
            }
            Route::WorkspaceRename { org, name } => {
                let id = self.backend(&org, true).await?;
                let current = self.workspace(id, &org, &name).await?;
                let (parts, body) = request.into_parts();
                let body = read_all(body, 1024 * 1024).await?;
                let v: Value = serde_json::from_slice(&body).map_err(|_| {
                    ArtifactoryError::bad_request("Request body is not a JSON:API document")
                        .into_response()
                })?;
                match v["data"]["attributes"]["name"].as_str() {
                    Some(new) if new != name => {
                        let w = self.rename(&parts, id, &current, new).await?;
                        json_response(StatusCode::OK, workspace_body(&w))
                    }
                    _ => json_response(StatusCode::OK, workspace_body(&current)),
                }
            }
            Route::OrgState => not_found(),
            Route::Entitlements { org } => {
                self.backend(&org, false).await?;
                json_response(
                    StatusCode::OK,
                    json!({"data": {"id": org, "type": "entitlement-sets", "attributes": {
                        "operations": false, "private-module-registry": true,
                        "state-storage": true, "teams": false, "vcs-integrations": false,
                    }}}),
                )
            }
            Route::Act { org, name, action } => {
                // Breaking someone else's lock is destructive: it needs
                // `delete`, like deleting the workspace (REQ-ACCESS-107).
                // Locking and unlocking your own lock need `write`.
                let need = if action == Action::ForceUnlock {
                    Need::Delete
                } else {
                    Need::Write
                };
                let id = self.backend_for(&org, Some(need)).await?;
                let w = self.workspace(id, &org, &name).await?;
                let body = read_all(request.into_body(), 1024 * 1024).await?;
                let reason = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|v| v["reason"].as_str().map(str::to_string));
                // M2 of the wave-core review: the lock is taken atomically
                // (two clients never both hold it), and only its holder
                // unlocks it; `force-unlock` breaks anyone's lock (the
                // caller holds delete on the backend repository, above).
                let changed = match action {
                    Action::Lock => arsenal_store::query(
                        "UPDATE compat_terraform_workspaces SET locked = true, \
                         lock_reason = $3, locked_by = $4, locked_at = now() \
                         WHERE repository_id = $1 AND name = $2 AND NOT locked",
                    )
                    .bind(id)
                    .bind(&name)
                    .bind(reason)
                    .bind(&self.user.username),
                    Action::Unlock | Action::ForceUnlock => arsenal_store::query(
                        "UPDATE compat_terraform_workspaces SET locked = false, \
                         lock_reason = NULL, locked_by = NULL, locked_at = NULL \
                         WHERE repository_id = $1 AND name = $2 \
                           AND (NOT locked OR $3 OR locked_by IS NOT DISTINCT FROM $4)",
                    )
                    .bind(id)
                    .bind(&name)
                    .bind(action == Action::ForceUnlock)
                    .bind(&self.user.username),
                }
                .execute(&self.state.db)
                .await
                .map_err(db_err)?
                .rows_affected();
                if changed == 0 {
                    let message = match action {
                        Action::Lock => format!("Workspace '{name}' is already locked"),
                        _ => format!("Workspace '{name}' is locked by another user"),
                    };
                    return Err(
                        ArtifactoryError::new(StatusCode::CONFLICT, message).into_response()
                    );
                }
                json_response(
                    StatusCode::OK,
                    workspace_body(&Workspace {
                        locked: action == Action::Lock,
                        ..w
                    }),
                )
            }
            Route::StateCreate { org, name } => {
                let id = self.backend(&org, true).await?;
                self.workspace(id, &org, &name).await?;
                self.refuse_foreign_lock(id, &name).await?;
                let (parts, body) = request.into_parts();
                let body = read_all(body, STATE_CAP).await?;
                let bytes = uploaded_state(&body)
                    .map_err(|m| ArtifactoryError::bad_request(m).into_response())?;
                let info = StateInfo::of(&bytes);
                // A backend with `encryptStates` (the default) keeps the
                // state encrypted at rest; the backend's reads decrypt it.
                let stored = if self.encrypts(&org).await? {
                    cipher(self.state).encrypt(&bytes)
                } else {
                    bytes
                };
                let mut put = internal(
                    &parts,
                    Method::PUT,
                    &org,
                    &state_path(&name),
                    Body::from(stored),
                );
                put.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
                let r = self.content(put, &org, &state_path(&name)).await;
                if !r.status().is_success() {
                    return Ok(r);
                }
                json_response(
                    StatusCode::CREATED,
                    state_version_body(&base, &org, &name, &info),
                )
            }
            Route::CurrentState { org, name } => {
                let id = self.backend(&org, false).await?;
                self.workspace(id, &org, &name).await?;
                let (parts, _) = request.into_parts();
                let info = self
                    .stored_state(&parts, &org, &name)
                    .await?
                    .ok_or_else(not_found)?;
                json_response(
                    StatusCode::OK,
                    state_version_body(&base, &org, &name, &info),
                )
            }
            Route::StateList { org, name } => {
                let id = self.backend(&org, false).await?;
                self.workspace(id, &org, &name).await?;
                let (parts, _) = request.into_parts();
                let info = self.stored_state(&parts, &org, &name).await?;
                json_response(StatusCode::OK, state_list_body(&org, &name, info.as_ref()))
            }
            Route::StateDownload { org, name } => {
                let id = self.backend(&org, false).await?;
                self.workspace(id, &org, &name).await?;
                let (parts, _) = request.into_parts();
                let bytes = self
                    .state_bytes(&parts, &org, &name)
                    .await?
                    .ok_or_else(not_found)?;
                let mut r = Body::from(bytes).into_response();
                r.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
                r
            }
            Route::ModuleSearch { repo } => {
                let files = self.modules(&repo).await?;
                json_ok(search_body(&files, &ModuleQuery::parse(query.as_deref())))
            }
            Route::ModuleList { repo, ns, name } => {
                let files = self.modules(&repo).await?;
                let q = ModuleQuery::parse(query.as_deref());
                json_ok(list_body(&files, ns.as_deref(), name.as_deref(), &q))
            }
            Route::ModuleLatest { repo, coords } => {
                let files = self.modules(&repo).await?;
                let latest = versions_of(&files, &coords).pop().ok_or_else(not_found)?;
                let mut entry = module_entry(latest);
                entry["versions"] = json!(versions_of(&files, &coords)
                    .iter()
                    .map(|m| m.version.clone())
                    .collect::<Vec<_>>());
                json_ok(entry)
            }
            Route::ModuleVersions { repo, coords } => {
                let files = self.modules(&repo).await?;
                let versions = versions_of(&files, &coords);
                if versions.is_empty() {
                    return Err(not_found());
                }
                json_ok(versions_body(&coords, &versions))
            }
            Route::ModuleDownload {
                repo,
                coords,
                version,
            } => {
                let files = self.modules(&repo).await?;
                let m = versions_of(&files, &coords)
                    .into_iter()
                    .find(|m| m.version == version)
                    .ok_or_else(not_found)?;
                let file = m.path.rsplit('/').next().unwrap_or_default();
                let get = format!(
                    "{base}/api/terraform/{}/v1/modules/download/{}/{}",
                    urlencoding::encode(&repo),
                    m.coords.id(),
                    file
                );
                let mut r = StatusCode::NO_CONTENT.into_response();
                if let Ok(v) = HeaderValue::from_str(&get) {
                    r.headers_mut().insert("x-terraform-get", v);
                }
                r
            }
            Route::ModuleArchive { repo, path } => {
                self.module_repo(&repo).await?;
                let (parts, _) = request.into_parts();
                let get = internal(&parts, Method::GET, &repo, &path, Body::empty());
                self.content(get, &repo, &path).await
            }
        })
    }

    /// The `terraformbackend` repository `org`, readable (and with `write`,
    /// deployable) by the caller; else `404` (unknown or unreadable) or `403`.
    async fn backend(&self, org: &str, write: bool) -> Res<Uuid> {
        self.backend_for(org, write.then_some(Need::Write)).await
    }

    /// [`Self::backend`] with the permission a write needs: `write` for
    /// creating, renaming, locking and state, `delete` for deleting a
    /// workspace (REQ-ACCESS-107).
    async fn backend_for(&self, org: &str, need: Option<Need>) -> Res<Uuid> {
        let (id, package_type, _) = self.repo(org).await?.ok_or_else(not_found)?;
        if !package_type.eq_ignore_ascii_case("terraformbackend") {
            return Err(not_found());
        }
        self.readable(org).await?;
        if let Some(need) = need {
            let (scope, action) = need.scope_and_action();
            let allowed = crate::compat::auth::token_allows(&self.user, scope, Some(id))
                && crate::compat::auth::may_access_repo(self.state, &self.user, id, action)
                    .await
                    .unwrap_or(false);
            if !allowed {
                return Err(ArtifactoryError::forbidden(format!(
                    "User '{}' is not permitted to {action} in '{org}'",
                    self.user.username
                ))
                .into_response());
            }
        }
        Ok(id)
    }

    /// Rename workspace `w` of backend `id` to `new`; its state file moves
    /// along. A locked workspace keeps its name (`409`), a taken or invalid
    /// name is `422`.
    async fn rename(
        &self,
        parts: &axum::http::request::Parts,
        id: Uuid,
        w: &Workspace,
        new: &str,
    ) -> Res<Workspace> {
        if !valid_workspace_name(new) {
            return Err(ArtifactoryError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("Invalid workspace name '{new}'"),
            )
            .into_response());
        }
        if w.locked {
            return Err(ArtifactoryError::new(
                StatusCode::CONFLICT,
                format!("Workspace '{}' is locked", w.name),
            )
            .into_response());
        }
        let moved = arsenal_store::query(
            "UPDATE compat_terraform_workspaces SET name = $3 \
             WHERE repository_id = $1 AND name = $2 AND NOT locked",
        )
        .bind(id)
        .bind(&w.name)
        .bind(new)
        .execute(&self.state.db)
        .await
        .map_err(|e| match &e {
            arsenal_store::Error::Database(d) if d.is_unique_violation() => ArtifactoryError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Name has already been taken",
            )
            .into_response(),
            _ => db_err(e),
        })?
        .rows_affected();
        if moved == 0 {
            return Err(ArtifactoryError::new(
                StatusCode::CONFLICT,
                format!("Workspace '{}' is locked", w.name),
            )
            .into_response());
        }
        let (old_path, new_path) = (state_path(&w.name), state_path(new));
        let get = internal(parts, Method::GET, &w.org, &old_path, Body::empty());
        let r = self.content(get, &w.org, &old_path).await;
        if r.status().is_success() {
            let bytes = read_all(r.into_body(), STATE_CAP).await?;
            let mut put = internal(parts, Method::PUT, &w.org, &new_path, Body::from(bytes));
            put.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            let r = self.content(put, &w.org, &new_path).await;
            if r.status().is_success() {
                let del = internal(parts, Method::DELETE, &w.org, &old_path, Body::empty());
                self.content(del, &w.org, &old_path).await;
            } else {
                tracing::warn!(status = %r.status(), "terraform state of a renamed workspace not moved");
            }
        }
        Ok(Workspace {
            name: new.to_string(),
            ..w.clone()
        })
    }

    async fn readable(&self, key: &str) -> Res<()> {
        let named = crate::compat::auth::readable_repos_named(
            self.state,
            Some(&self.user),
            &[key.to_string()],
        )
        .await
        .map_err(|_| not_found())?;
        if named.is_empty() {
            return Err(not_found());
        }
        Ok(())
    }

    /// `(id, package type, config)` of the compat repository `key`.
    async fn repo(&self, key: &str) -> Res<Option<(Uuid, String, Value)>> {
        arsenal_store::query_as::<_, (Uuid, String, Value)>(
            "SELECT r.id, c.package_type, c.config FROM repositories r \
             JOIN compat_repo_config c ON c.repository_id = r.id WHERE r.key = $1",
        )
        .bind(key)
        .fetch_optional(&self.state.db)
        .await
        .map_err(db_err)
    }

    /// `409` when another user holds the workspace's lock: only the
    /// holder writes state while it is locked (M2 of the wave-core review).
    async fn refuse_foreign_lock(&self, id: Uuid, name: &str) -> Res<()> {
        let holder: Option<Option<String>> = arsenal_store::query_scalar(
            "SELECT locked_by FROM compat_terraform_workspaces \
             WHERE repository_id = $1 AND name = $2 AND locked",
        )
        .bind(id)
        .bind(name)
        .fetch_optional(&self.state.db)
        .await
        .map_err(db_err)?;
        match holder {
            Some(by) if by.as_deref() != Some(self.user.username.as_str()) => {
                Err(ArtifactoryError::new(
                    StatusCode::CONFLICT,
                    format!("Workspace '{name}' is locked by another user"),
                )
                .into_response())
            }
            _ => Ok(()),
        }
    }

    async fn workspace(&self, id: Uuid, org: &str, name: &str) -> Res<Workspace> {
        let row = arsenal_store::query_as::<_, (bool, DateTime<Utc>)>(
            "SELECT locked, created_at FROM compat_terraform_workspaces \
             WHERE repository_id = $1 AND name = $2",
        )
        .bind(id)
        .bind(name)
        .fetch_optional(&self.state.db)
        .await
        .map_err(db_err)?;
        let (locked, created) = row.ok_or_else(not_found)?;
        Ok(Workspace {
            org: org.to_string(),
            name: name.to_string(),
            locked,
            created,
        })
    }

    async fn stored_state(
        &self,
        parts: &axum::http::request::Parts,
        org: &str,
        name: &str,
    ) -> Res<Option<StateInfo>> {
        let bytes = self.state_bytes(parts, org, name).await?;
        Ok(bytes.as_deref().map(StateInfo::of))
    }

    /// The plain state of workspace `name` (`None` without one), read
    /// through the content path with the caller's permissions and
    /// decrypted when it was stored encrypted.
    async fn state_bytes(
        &self,
        parts: &axum::http::request::Parts,
        org: &str,
        name: &str,
    ) -> Res<Option<Vec<u8>>> {
        let get = internal(parts, Method::GET, org, &state_path(name), Body::empty());
        let r = self.content(get, org, &state_path(name)).await;
        if r.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !r.status().is_success() {
            return Err(r);
        }
        let bytes = read_all(r.into_body(), STATE_CAP).await?;
        Ok(Some(plain_state(&cipher(self.state), bytes)))
    }

    /// Whether backend `org` stores states encrypted (`encryptStates`,
    /// default on).
    async fn encrypts(&self, org: &str) -> Res<bool> {
        let (_, _, config) = self.repo(org).await?.ok_or_else(not_found)?;
        Ok(encrypts_states(&config))
    }

    async fn content(&self, request: Request, key: &str, path: &str) -> Response {
        crate::compat::content::content(
            self.state,
            self.auth,
            self.native.clone(),
            request,
            &urlencoding::encode(key),
            &encode_path(path),
        )
        .await
    }

    /// The terraform module repository `key`; `404 Not found` for anything
    /// else (unknown, unreadable, a provider or another package type).
    async fn module_repo(&self, key: &str) -> Res<Uuid> {
        let (id, package_type, config) = self.repo(key).await?.ok_or_else(not_found)?;
        let module = config["terraformType"]
            .as_str()
            .is_none_or(|t| t.eq_ignore_ascii_case("module"));
        if !package_type.eq_ignore_ascii_case("terraform") || !module {
            return Err(not_found());
        }
        Ok(id)
    }

    /// The module versions of `key` the caller may read, in path order.
    async fn modules(&self, key: &str) -> Res<Vec<ModuleFile>> {
        let id = self.module_repo(key).await?;
        let whole = crate::compat::auth::readable_repos_named(
            self.state,
            Some(&self.user),
            &[key.to_string()],
        )
        .await
        .map_err(|_| not_found())?;
        let scope =
            crate::compat::items::read_scope(self.state, Some(&self.user), whole, None, |k| {
                k == key
            })
            .await;
        if scope.key(&id).is_none() {
            return Err(not_found());
        }
        let filter = crate::compat::items::ItemFilter::default();
        let items = crate::compat::items::load(&self.state.db, &scope, &filter)
            .await
            .map_err(IntoResponse::into_response)?;
        Ok(items
            .iter()
            .filter(|i| !i.item.folder)
            .filter_map(|i| {
                parse_module_path(&crate::compat::items::full_path(&i.item), i.item.created)
            })
            .collect())
    }
}

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, axum::Json(body)).into_response()
}

async fn read_all(body: Body, cap: usize) -> Res<Vec<u8>> {
    use futures::StreamExt as _;
    let refuse = || ArtifactoryError::bad_request("Unreadable or oversized body").into_response();
    let mut stream = body.into_data_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| refuse())?;
        if buf.len() + chunk.len() > cap {
            return Err(refuse());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// A content request on behalf of the caller: its credentials and
/// connection, a new method, URI and body.
fn internal(
    parts: &axum::http::request::Parts,
    method: Method,
    key: &str,
    path: &str,
    body: Body,
) -> Request {
    let mut p = parts.clone_without_body();
    p.method = method;
    let uri = format!(
        "/artifactory/{}/{}",
        urlencoding::encode(key),
        encode_path(path)
    );
    p.uri = uri
        .parse()
        .unwrap_or_else(|_| "/artifactory/".parse().expect("static uri"));
    for h in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
        header::EXPECT,
        header::ACCEPT_ENCODING,
        header::RANGE,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
    ] {
        p.headers.remove(h);
    }
    Request::from_parts(p, body)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn files(paths: &[&str]) -> Vec<ModuleFile> {
        paths
            .iter()
            .filter_map(|p| parse_module_path(p, t0()))
            .collect()
    }

    #[test]
    fn parses_backend_routes() {
        let g = Method::GET;
        let p = Method::POST;
        assert_eq!(parse(&g, "remote/v2/ping"), Some(Route::Ping));
        assert_eq!(
            parse(&p, "remote/v2/workspaces/b__w1/actions/force-unlock"),
            Some(Route::Act {
                org: "b".into(),
                name: "w1".into(),
                action: Action::ForceUnlock
            })
        );
        assert_eq!(
            parse(&g, "remote/v2/state-versions/b__w1__state.latest"),
            Some(Route::CurrentState {
                org: "b".into(),
                name: "w1".into()
            })
        );
        assert_eq!(
            parse(&g, "remote/v2/workspaces/b__w1/state.latest/state-download"),
            Some(Route::StateDownload {
                org: "b".into(),
                name: "w1".into()
            })
        );
        // The original answers 404 for these forms.
        assert_eq!(parse(&g, "v2/ping"), None);
        assert_eq!(parse(&g, "b/terraform.json"), None);
        assert_eq!(
            parse(&p, "remote/v2/organizations/b/workspaces/w1/actions/lock"),
            None
        );
        assert_eq!(
            parse(&g, "remote/v2/organizations/b/workspaces/w1/state-list"),
            None
        );
        assert_eq!(parse(&Method::PUT, "remote/v2/state-versions/0b6c"), None);
        assert_eq!(
            parse(&p, "remote/v2/workspaces/nounderscore/actions/lock"),
            None
        );
    }

    #[test]
    fn parses_workspace_management_in_both_id_forms() {
        let (g, p) = (Method::GET, Method::POST);
        let (patch, del) = (Method::PATCH, Method::DELETE);
        let ow = |org: &str, name: &str| (org.to_string(), name.to_string());
        assert_eq!(
            parse(&g, "remote/v2/workspaces/b__w1/workspaces"),
            Some(Route::WorkspaceListAll { org: "b".into() })
        );
        assert_eq!(
            parse(&p, "remote/v2/workspaces/b__w1/workspaces"),
            Some(Route::WorkspaceCreate { org: "b".into() })
        );
        let (org, name) = ow("b", "w2");
        assert_eq!(
            parse(&g, "remote/v2/workspaces/b__w1/workspaces/w2"),
            Some(Route::WorkspaceGet {
                org: org.clone(),
                name: name.clone()
            })
        );
        assert_eq!(
            parse(&patch, "remote/v2/workspaces/b__w1/workspaces/w2"),
            Some(Route::WorkspaceRename {
                org: org.clone(),
                name: name.clone()
            })
        );
        assert_eq!(
            parse(&del, "remote/v2/workspaces/b__w1/workspaces/w2"),
            Some(Route::WorkspaceDelete { org, name })
        );
        assert_eq!(
            parse(&patch, "remote/v2/organizations/b/workspaces/w1"),
            Some(Route::WorkspaceRename {
                org: "b".into(),
                name: "w1".into()
            })
        );
        assert_eq!(
            parse(&g, "remote/v2/organizations/b"),
            Some(Route::Organization { org: "b".into() })
        );
        assert_eq!(
            parse(
                &g,
                "remote/v2/workspaces/b__w1/current-state-version-outputs"
            ),
            Some(Route::CurrentOutputs {
                org: "b".into(),
                name: "w1".into()
            })
        );
        // No workspace id: nothing to name the backend by.
        assert_eq!(parse(&g, "remote/v2/workspaces/plain/workspaces"), None);
    }

    #[test]
    fn organisation_scoped_state_routes_are_registered_but_not_found() {
        let put = Method::PUT;
        for (m, p) in [
            (
                Method::GET,
                "remote/v2/organizations/b/current-state-version",
            ),
            (Method::GET, "remote/v2/organizations/b/state-list"),
            (Method::GET, "remote/v2/organizations/b/s1/state-download"),
            (Method::POST, "remote/v2/organizations/b/actions/lock"),
            (Method::POST, "remote/v2/organizations/b/state-versions"),
            (put, "remote/v2/organizations/b/state-versions/0000"),
        ] {
            assert_eq!(parse(&m, p), Some(Route::OrgState), "{m} {p}");
        }
        // A workspace named like a state route is still a workspace.
        assert_eq!(
            parse(
                &Method::GET,
                "remote/v2/organizations/b/workspaces/state-download"
            ),
            Some(Route::WorkspaceGet {
                org: "b".into(),
                name: "state-download".into()
            })
        );
    }

    #[test]
    fn options_lists_the_registered_methods() {
        assert_eq!(
            allowed("remote/v2/organizations/b/workspaces/w1"),
            vec!["GET", "HEAD", "PATCH", "DELETE"]
        );
        assert_eq!(
            allowed("remote/v2/workspaces/b__w1/workspaces"),
            vec!["GET", "HEAD", "POST"]
        );
        assert_eq!(
            allowed("remote/v2/organizations/b/state-versions/0000"),
            vec!["PUT"]
        );
        assert!(allowed("remote/v2/organizations/b/workspaces/w1/state-list").is_empty());
    }

    #[test]
    fn outputs_withhold_sensitive_values() {
        let state = json!({"outputs": {
            "hello": {"value": "hi", "type": "string"},
            "secret": {"value": "s3", "type": "string", "sensitive": true},
        }});
        let doc = outputs_body(&state);
        let data = doc["data"].as_array().unwrap();
        assert_eq!(data.len(), 2);
        let by = |n: &str| {
            data.iter()
                .find(|o| o["attributes"]["name"] == n)
                .unwrap()
                .clone()
        };
        assert_eq!(by("hello")["attributes"]["value"], "hi");
        assert_eq!(by("hello")["type"], "state-version-outputs");
        assert_eq!(by("secret")["attributes"]["sensitive"], true);
        assert_eq!(by("secret")["attributes"]["value"], Value::Null);
        assert_eq!(outputs_body(&json!({}))["data"], json!([]));
    }

    #[test]
    fn states_are_encrypted_unless_switched_off_and_read_back_plain() {
        assert!(encrypts_states(&json!({})));
        assert!(encrypts_states(&json!({"encryptStates": true})));
        assert!(!encrypts_states(&json!({"encryptStates": false})));
        let c = crate::services::encryption::CredentialEncryption::from_passphrase("k");
        let plain = br#"{"version":4,"serial":1}"#.to_vec();
        let sealed = c.encrypt(&plain);
        assert_ne!(sealed, plain);
        assert_eq!(plain_state(&c, sealed), plain);
        // A state stored without encryption is served as stored.
        assert_eq!(plain_state(&c, plain.clone()), plain);
    }

    #[test]
    fn parses_module_routes() {
        let g = Method::GET;
        assert_eq!(
            parse(&g, "m/v1/modules/search"),
            Some(Route::ModuleSearch { repo: "m".into() })
        );
        assert_eq!(
            parse(&g, "m/v1/modules/ns1/"),
            Some(Route::ModuleList {
                repo: "m".into(),
                ns: Some("ns1".into()),
                name: None
            })
        );
        assert_eq!(
            parse(&g, "m/v1/modules/a/b/c/1.0.0/download"),
            Some(Route::ModuleDownload {
                repo: "m".into(),
                coords: Coords::new("a", "b", "c"),
                version: "1.0.0".into()
            })
        );
        assert_eq!(
            parse(&g, "m/v1/modules/download/a/b/c/1.0.0.zip"),
            Some(Route::ModuleArchive {
                repo: "m".into(),
                path: "a/b/c/1.0.0.zip".into()
            })
        );
        assert_eq!(parse(&Method::POST, "m/v1/modules/search"), None);
    }

    #[test]
    fn module_paths() {
        let m = parse_module_path("ns/mod/aws/1.2.0.zip", t0()).unwrap();
        assert_eq!(m.coords.id(), "ns/mod/aws");
        assert_eq!(m.version, "1.2.0");
        assert_eq!(
            parse_module_path("ns/mod/aws/1.0.tar.gz", t0())
                .unwrap()
                .version,
            "1.0"
        );
        assert!(parse_module_path("ns/mod/1.0.0.zip", t0()).is_none());
        assert!(parse_module_path("ns/mod/aws/x/1.0.0.zip", t0()).is_none());
        assert!(parse_module_path("ns/mod/aws/readme.txt", t0()).is_none());
        assert!(parse_module_path("ns/mod/aws/.zip", t0()).is_none());
    }

    #[test]
    fn search_filters_and_pages() {
        let f = files(&[
            "afsns/afsmod/afsprov/1.0.0.zip",
            "afsns/afsmod/afsprov/1.1.0.zip",
            "afsns/other/aws/0.1.0.zip",
        ]);
        let all = search_body(&f, &ModuleQuery::parse(None));
        assert_eq!(all["meta"]["limit"], 100);
        assert_eq!(all["meta"]["next_offset"], 3);
        assert_eq!(all["meta"]["prev_offset"], 0);
        assert_eq!(all["modules"][2]["id"], "afsns/other/aws");
        assert_eq!(all["modules"][2]["tag"], "0.1.0");
        assert_eq!(all["modules"][2]["verified"], false);
        let n = |q: &str| {
            search_body(&f, &ModuleQuery::parse(Some(q)))["modules"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(n("q=fsmo"), 2);
        assert_eq!(n("q=afsns"), 0);
        assert_eq!(n("q=AFSMOD"), 0);
        assert_eq!(n("provider=aws"), 1);
        assert_eq!(n("namespace=zzz"), 0);
        assert_eq!(n("limit=0"), 3);
        let p = search_body(&f, &ModuleQuery::parse(Some("limit=1&offset=1")));
        assert_eq!(p["modules"].as_array().unwrap().len(), 1);
        assert_eq!(p["meta"]["current_offset"], 1);
        assert_eq!(p["meta"]["next_offset"], 2);
        assert_eq!(p["meta"]["prev_offset"], 0);
    }

    #[test]
    fn listing_shows_latest_per_module() {
        let f = files(&["n/m/p/1.10.0.zip", "n/m/p/1.9.0.zip", "o/m/p/0.1.0.zip"]);
        let all = list_body(&f, None, None, &ModuleQuery::parse(None));
        assert_eq!(all["modules"].as_array().unwrap().len(), 2);
        assert_eq!(all["modules"][0]["version"], "1.10.0");
        let ns = list_body(&f, Some("o"), None, &ModuleQuery::parse(None));
        assert_eq!(ns["modules"][0]["id"], "o/m/p");
        assert_eq!(ns["modules"].as_array().unwrap().len(), 1);
        let c = Coords::new("n", "m", "p");
        let v = versions_of(&f, &c);
        assert_eq!(
            versions_body(&c, &v)["modules"][0]["versions"][1]["version"],
            "1.10.0"
        );
    }

    #[test]
    fn version_order_is_semver_first() {
        use std::cmp::Ordering::*;
        assert_eq!(version_cmp("1.10.0", "1.9.0"), Greater);
        assert_eq!(version_cmp("1.0.0-rc.1", "1.0.0"), Less);
        assert_eq!(version_cmp("abc", "1.0.0"), Less);
        assert_eq!(version_cmp("b", "a"), Greater);
    }

    #[test]
    fn workspace_names() {
        assert!(valid_workspace_name("w1"));
        assert!(valid_workspace_name("ws-12_x"));
        assert!(!valid_workspace_name(""));
        assert!(!valid_workspace_name("../x"));
        assert!(!valid_workspace_name("a/b"));
        assert!(!valid_workspace_name(".."));
        assert_eq!(state_path("w1"), "workspaces/w1/state.latest.json");
        assert_eq!(
            split_workspace_id("b__w__x"),
            Some(("b__w".into(), "x".into()))
        );
        assert!(!valid_workspace_name("w__x"));
        assert_eq!(split_workspace_id("__w"), None);
    }

    #[test]
    fn uploaded_state_needs_content_and_matching_md5() {
        let st = br#"{"serial":3,"lineage":"l"}"#;
        let b64 = base64::engine::general_purpose::STANDARD.encode(st);
        let md5 = hex::encode(md5::Md5::digest(st));
        let body =
            |attrs: Value| serde_json::to_vec(&json!({"data": {"attributes": attrs}})).unwrap();
        assert!(uploaded_state(&body(json!({"serial": 1, "md5": "x"}))).is_err());
        assert!(uploaded_state(&body(json!({"state": b64, "md5": "x"}))).is_err());
        assert!(uploaded_state(&body(json!({"state": "!!"}))).is_err());
        assert!(uploaded_state(b"nope").is_err());
        assert_eq!(
            uploaded_state(&body(json!({"state": b64, "md5": md5}))).unwrap(),
            st
        );
        let info = StateInfo::of(st);
        assert_eq!(info.serial, 3);
        assert_eq!(info.lineage, "l");
        assert_eq!(info.size, st.len());
    }

    #[test]
    fn state_bodies() {
        let info = StateInfo {
            serial: 1,
            ..Default::default()
        };
        let v = state_version_body("http://h/artifactory", "b", "w1", &info);
        assert_eq!(v["data"]["id"], STATE_ID);
        assert_eq!(
            v["data"]["attributes"]["hosted-state-download-url"],
            "http://h/artifactory/api/terraform/remote/v2/workspaces/b__w1/state.latest/state-download"
        );
        let l = state_list_body("b", "w1", Some(&info));
        assert_eq!(l["data"]["organization"], "b");
        assert_eq!(l["data"]["workspaceName"], "w1");
        assert_eq!(l["data"]["states"][0]["serial"], 1);
        assert_eq!(
            l["data"]["states"][0]["path"],
            "workspaces/w1/state.latest.json"
        );
        assert_eq!(
            state_list_body("b", "w1", None)["data"]["states"],
            json!([])
        );
        let w = workspace_body(&Workspace {
            org: "b".into(),
            name: "w1".into(),
            locked: true,
            created: t0(),
        });
        assert_eq!(w["data"]["id"], "b__w1");
        assert_eq!(w["data"]["attributes"]["locked"], true);
    }
}
