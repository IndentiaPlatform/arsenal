//! Machine-learning repositories (CLOUD-054, -068) under
//! `$AF/api/machinelearning/<key>/...`.
//!
//! A model (or dataset) version is uploaded in a transaction:
//!
//! - **Start:** `POST [<entityType>/]<name>/start-transaction[/<version>]`
//!   answers a numeric `transactionId` and the upload folders below
//!   `models/<name>/tmp/<version>/<tx>` (`datasets/...` for `dataset/`). A
//!   missing version is the UTC timestamp `yyyy-MM-dd-HH-mm-ss-SSS`. Only
//!   `model/` and `dataset/` are entity types; any other leading segment is
//!   part of the name.
//! - **Upload:** the client deploys its files below those folders with
//!   ordinary `PUT`s.
//! - **Commit:** `PUT [<type>/]model-manifest/<name>/<v>/<tx>/model-manifest.json`
//!   or `PUT [<type>/]entity-manifest/<name>/<v>/<tx>` with the manifest in
//!   the form part `modelManifest` (`datasetManifest`). A missing part is a
//!   `400` naming `model-manifest.json` (`dataset-manifest.json`); a part
//!   that is not an acceptable manifest is a plain `400`. The manifest's
//!   artifact entries must match the uploaded files by size and SHA-256; the
//!   files are then copied to `<root>/<name>/<v>/` with the manifest.
//! - **Read:** `GET [<type>/]entity-manifest/<name>/<v>` serves the committed
//!   manifest (`404` before a commit).

use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks::{self, FmtRepo};
use crate::compat::formats::index::store;
use crate::compat::formats::lang::{deploy_bytes, readable, upload_form};

/// Largest commit form.
const MAX_FORM: usize = 16 << 20;

/// The entity a transaction uploads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entity {
    Model,
    Dataset,
}

impl Entity {
    fn of(segment: &str) -> Option<Self> {
        match segment {
            "model" => Some(Entity::Model),
            "dataset" => Some(Entity::Dataset),
            _ => None,
        }
    }

    /// The repository folder of the entity type.
    pub fn root(self) -> &'static str {
        match self {
            Entity::Model => "models",
            Entity::Dataset => "datasets",
        }
    }

    /// The upload folder of the entity's files.
    pub fn files_dir(self) -> &'static str {
        match self {
            Entity::Model => "model",
            Entity::Dataset => "dataset",
        }
    }

    /// The manifest file name (also the missing-field message).
    pub fn manifest_file(self) -> &'static str {
        match self {
            Entity::Model => "model-manifest.json",
            Entity::Dataset => "dataset-manifest.json",
        }
    }

    /// The form part carrying the manifest.
    pub fn manifest_part(self) -> &'static str {
        match self {
            Entity::Model => "modelManifest",
            Entity::Dataset => "datasetManifest",
        }
    }

    /// The manifest keys listing artifacts (the first is required).
    fn artifact_keys(self) -> &'static [&'static str] {
        match self {
            Entity::Model => &["modelArtifacts", "dependencyArtifacts", "codeArtifacts"],
            Entity::Dataset => &["datasetArtifacts"],
        }
    }
}

/// A request answered here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Start {
        entity: Entity,
        name: String,
        version: Option<String>,
    },
    Commit {
        entity: Entity,
        name: String,
        version: String,
        tx: String,
    },
    Manifest {
        entity: Entity,
        name: String,
        version: String,
    },
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains('\\')
}

/// `(entity, rest)`: a leading `model/` or `dataset/` segment selects the
/// entity type when something follows it.
fn entity_prefix<'a>(segs: &'a [&'a str]) -> (Entity, &'a [&'a str]) {
    match segs {
        [first, rest @ ..] if !rest.is_empty() => match Entity::of(first) {
            Some(e) => (e, rest),
            None => (Entity::Model, segs),
        },
        _ => (Entity::Model, segs),
    }
}

/// The route of `rest` (decoded, below the key).
pub fn route(method: &Method, rest: &str) -> Option<Route> {
    let segs: Vec<&str> = rest.trim_matches('/').split('/').collect();
    if !segs.iter().all(|s| valid_segment(s)) {
        return None;
    }
    match *method {
        Method::POST => {
            let at = segs.iter().position(|s| *s == "start-transaction")?;
            let (before, after) = (&segs[..at], &segs[at + 1..]);
            let (entity, name) = entity_prefix(before);
            if name.is_empty() || after.len() > 1 {
                return None;
            }
            Some(Route::Start {
                entity,
                name: name.join("/"),
                version: after.first().map(|v| v.to_string()),
            })
        }
        Method::PUT => {
            let (entity, segs) = match segs.as_slice() {
                [first, kind, ..]
                    if Entity::of(first).is_some()
                        && matches!(*kind, "model-manifest" | "entity-manifest") =>
                {
                    (Entity::of(first)?, &segs[1..])
                }
                _ => (Entity::Model, &segs[..]),
            };
            let (kind, tail) = segs.split_first()?;
            let tail = match *kind {
                "model-manifest" => match tail.split_last()? {
                    (&"model-manifest.json", t) | (&"dataset-manifest.json", t) => t,
                    _ => return None,
                },
                "entity-manifest" => tail,
                _ => return None,
            };
            let [name @ .., version, tx] = tail else {
                return None;
            };
            (!name.is_empty()).then(|| Route::Commit {
                entity,
                name: name.join("/"),
                version: version.to_string(),
                tx: tx.to_string(),
            })
        }
        Method::GET | Method::HEAD => {
            let (entity, segs) = match segs.as_slice() {
                [first, "entity-manifest", ..] if Entity::of(first).is_some() => {
                    (Entity::of(first)?, &segs[1..])
                }
                _ => (Entity::Model, &segs[..]),
            };
            let ("entity-manifest", tail) = segs.split_first().map(|(k, t)| (*k, t))? else {
                return None;
            };
            let [name @ .., version] = tail else {
                return None;
            };
            (!name.is_empty()).then(|| Route::Manifest {
                entity,
                name: name.join("/"),
                version: version.to_string(),
            })
        }
        _ => None,
    }
}

/// The lead folder of a transaction.
pub fn lead_path(entity: Entity, name: &str, version: &str, tx: &str) -> String {
    format!("{}/{name}/tmp/{version}/{tx}", entity.root())
}

/// The folder of a committed version.
pub fn version_path(entity: Entity, name: &str, version: &str) -> String {
    format!("{}/{name}/{version}", entity.root())
}

/// The start-transaction answer.
pub fn start_doc(entity: Entity, name: &str, version: &str, tx: &str) -> Value {
    let lead = lead_path(entity, name, version, tx);
    json!({
        "transactionId": tx,
        "leadUploadPath": lead,
        "filesUploadPath": format!("{lead}/{}", entity.files_dir()),
        "codeUploadPath": format!("{lead}/code"),
        "dependenciesUploadPath": format!("{lead}/code"),
    })
}

/// A fresh transaction id: the epoch milliseconds and three random digits.
pub fn new_transaction_id() -> String {
    let millis = chrono::Utc::now().timestamp_millis();
    let jitter = uuid::Uuid::new_v4().as_u128() % 1000;
    format!("{millis}{jitter:03}")
}

/// The version a transaction without one gets.
pub fn timestamp_version() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%d-%H-%M-%S-%3f")
        .to_string()
}

/// One uploaded file of a transaction: path below the lead folder, size,
/// SHA-256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub rel: String,
    pub size: i64,
    pub sha256: String,
}

/// Check a manifest against the uploaded files; `Err` is the `400` message
/// (never naming the manifest file, which is the missing-part message).
pub fn check_manifest(
    entity: Entity,
    manifest: &Value,
    uploaded: &[Uploaded],
) -> Result<(), String> {
    let doc = manifest
        .as_object()
        .ok_or("Invalid manifest: not a JSON object")?;
    if !doc.get("createdDate").is_some_and(Value::is_string) {
        return Err("Invalid manifest: createdDate is required".into());
    }
    let keys = entity.artifact_keys();
    if !doc.get(keys[0]).is_some_and(Value::is_array) {
        return Err(format!("Invalid manifest: {} is required", keys[0]));
    }
    for key in keys {
        for a in doc
            .get(*key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let path = a
                .get("path")
                .and_then(Value::as_str)
                .map(|p| p.trim_start_matches('/'))
                .filter(|p| !p.is_empty())
                .ok_or_else(|| format!("Invalid manifest: an entry of {key} has no path"))?;
            let size = a.get("size").and_then(Value::as_i64);
            let sha = a.get("sha256").and_then(Value::as_str);
            let found = uploaded
                .iter()
                .find(|u| u.rel == path || u.rel.ends_with(&format!("/{path}")));
            let ok = found.is_some_and(|u| {
                Some(u.size) == size && sha.is_some_and(|s| s.eq_ignore_ascii_case(&u.sha256))
            });
            if !ok {
                return Err(format!(
                    "Invalid manifest: artifact {path} does not match an uploaded file"
                ));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ serve ----

/// The machine-learning API of a repository; `Err` hands anything else on.
pub async fn serve(
    state: &SharedState,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let decoded = urlencoding::decode(rest)
        .map(|r| r.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    let Some(route) = route(request.method(), &decoded) else {
        return Err(Box::new(request));
    };
    let Some(repo) = hooks::repo(state, key)
        .await
        .filter(|r| r.package_type == "machinelearning")
    else {
        return Err(Box::new(request));
    };
    Ok(answer(state, &repo, route, request)
        .await
        .unwrap_or_else(|resp| resp))
}

fn bad(message: impl Into<String>) -> Response {
    ArtifactoryError::bad_request(message.into()).into_response()
}

async fn answer(
    state: &SharedState,
    repo: &FmtRepo,
    route: Route,
    request: Request,
) -> Result<Response, Response> {
    let headers = request.headers().clone();
    readable(&headers, &repo.key).await?;
    match route {
        Route::Start {
            entity,
            name,
            version,
        } => {
            let version = version.unwrap_or_else(timestamp_version);
            let tx = new_transaction_id();
            Ok(axum::Json(start_doc(entity, &name, &version, &tx)).into_response())
        }
        Route::Manifest {
            entity,
            name,
            version,
        } => {
            let path = format!(
                "{}/{}",
                version_path(entity, &name, &version),
                entity.manifest_file()
            );
            let not_found = || {
                ArtifactoryError::not_found(format!(
                    "No committed manifest for {name} version {version}"
                ))
                .into_response()
            };
            let bytes = store::read(state, &repo.key, &path)
                .await
                .ok()
                .flatten()
                .ok_or_else(not_found)?;
            let doc: Value = serde_json::from_slice(&bytes).map_err(|_| not_found())?;
            Ok(axum::Json(doc).into_response())
        }
        Route::Commit {
            entity,
            name,
            version,
            tx,
        } => commit(state, repo, entity, &name, &version, &tx, request).await,
    }
}

/// The manifest part of a commit form; `Err` is the missing-field `400`.
async fn manifest_part(entity: Entity, request: Request) -> Result<Bytes, Response> {
    let missing = || {
        bad(format!(
            "Missing required form field: {}",
            entity.manifest_file()
        ))
    };
    let multipart = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.to_ascii_lowercase().starts_with("multipart/form-data"));
    if !multipart {
        return Err(missing());
    }
    let parts = upload_form(request, MAX_FORM).await?;
    parts
        .into_iter()
        .find(|(n, _, _)| n == entity.manifest_part())
        .map(|(_, _, b)| b)
        .ok_or_else(missing)
}

#[allow(clippy::too_many_arguments)]
async fn commit(
    state: &SharedState,
    repo: &FmtRepo,
    entity: Entity,
    name: &str,
    version: &str,
    tx: &str,
    request: Request,
) -> Result<Response, Response> {
    let headers: HeaderMap = request.headers().clone();
    let raw = manifest_part(entity, request).await?;
    let manifest: Value =
        serde_json::from_slice(&raw).map_err(|_| bad("Invalid manifest: not valid JSON"))?;
    let lead = lead_path(entity, name, version, tx);
    let uploaded = uploaded(state, repo, &lead)
        .await
        .map_err(|e| ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response())?;
    check_manifest(entity, &manifest, &uploaded).map_err(bad)?;
    let target = version_path(entity, name, version);
    for u in &uploaded {
        let bytes = store::read(state, &repo.key, &format!("{lead}/{}", u.rel))
            .await
            .map_err(|e| {
                ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e).into_response()
            })?
            .ok_or_else(|| bad(format!("Uploaded file {} disappeared", u.rel)))?;
        deploy_bytes(&headers, &repo.key, &format!("{target}/{}", u.rel), bytes).await?;
    }
    let path = format!("{target}/{}", entity.manifest_file());
    deploy_bytes(&headers, &repo.key, &path, raw).await?;
    Ok((
        StatusCode::CREATED,
        axum::Json(json!({
            "repo": repo.key,
            "path": format!("/{path}"),
            "uri": format!("/{}/{path}", repo.key),
        })),
    )
        .into_response())
}

/// The files uploaded below `lead`.
async fn uploaded(
    state: &SharedState,
    repo: &FmtRepo,
    lead: &str,
) -> Result<Vec<Uploaded>, String> {
    let prefix = format!("{lead}/");
    let rows: Vec<(String, i64, String)> = arsenal_store::query_as(
        "SELECT path, size_bytes, checksum_sha256 FROM artifacts \
         WHERE repository_id = $1 AND is_deleted = false AND starts_with(path, $2)",
    )
    .bind(repo.id)
    .bind(&prefix)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|(path, size, sha)| {
            Some(Uploaded {
                rel: path.strip_prefix(&prefix)?.to_string(),
                size,
                sha256: sha.trim().to_string(),
            })
        })
        .collect())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn start(e: Entity, n: &str, v: Option<&str>) -> Option<Route> {
        Some(Route::Start {
            entity: e,
            name: n.into(),
            version: v.map(str::to_string),
        })
    }

    #[test]
    fn start_routes() {
        let p = Method::POST;
        assert_eq!(
            route(&p, "m/start-transaction/1.0"),
            start(Entity::Model, "m", Some("1.0"))
        );
        assert_eq!(
            route(&p, "m/start-transaction"),
            start(Entity::Model, "m", None)
        );
        assert_eq!(
            route(&p, "model/m/start-transaction/1.0"),
            start(Entity::Model, "m", Some("1.0"))
        );
        assert_eq!(
            route(&p, "dataset/d/start-transaction/1.0"),
            start(Entity::Dataset, "d", Some("1.0"))
        );
        assert_eq!(
            route(&p, "x/m/start-transaction/1.0"),
            start(Entity::Model, "x/m", Some("1.0"))
        );
        assert_eq!(
            route(&p, "model/start-transaction"),
            start(Entity::Model, "model", None)
        );
        assert_eq!(route(&p, "start-transaction/1.0"), None);
        assert_eq!(route(&p, "m/start-transaction/1/2"), None);
        assert_eq!(route(&p, "../start-transaction/1"), None);
    }

    #[test]
    fn commit_and_manifest_routes() {
        let u = Method::PUT;
        let commit = |e, n: &str| {
            Some(Route::Commit {
                entity: e,
                name: n.into(),
                version: "1.0".into(),
                tx: "7".into(),
            })
        };
        assert_eq!(
            route(&u, "model-manifest/m/1.0/7/model-manifest.json"),
            commit(Entity::Model, "m")
        );
        assert_eq!(
            route(&u, "entity-manifest/m/1.0/7"),
            commit(Entity::Model, "m")
        );
        assert_eq!(
            route(&u, "dataset/entity-manifest/d/1.0/7"),
            commit(Entity::Dataset, "d")
        );
        assert_eq!(
            route(&u, "model/model-manifest/m/1.0/7/model-manifest.json"),
            commit(Entity::Model, "m")
        );
        assert_eq!(route(&u, "model-manifest/m/1.0/7/other.json"), None);
        assert_eq!(route(&u, "entity-manifest/1.0/7"), None);
        assert_eq!(route(&u, "models/m/tmp/1.0/7/model/w.bin"), None);
        let g = Method::GET;
        assert_eq!(
            route(&g, "entity-manifest/m/9.9"),
            Some(Route::Manifest {
                entity: Entity::Model,
                name: "m".into(),
                version: "9.9".into()
            })
        );
        assert_eq!(
            route(&g, "dataset/entity-manifest/d/9.9"),
            Some(Route::Manifest {
                entity: Entity::Dataset,
                name: "d".into(),
                version: "9.9".into()
            })
        );
        assert_eq!(route(&g, "models/m/1.0/w.bin"), None);
    }

    #[test]
    fn start_documents() {
        let d = start_doc(Entity::Model, "m", "1.0", "42");
        assert_eq!(d["leadUploadPath"], "models/m/tmp/1.0/42");
        assert_eq!(d["filesUploadPath"], "models/m/tmp/1.0/42/model");
        assert_eq!(d["codeUploadPath"], "models/m/tmp/1.0/42/code");
        assert_eq!(d["dependenciesUploadPath"], "models/m/tmp/1.0/42/code");
        let d = start_doc(Entity::Dataset, "d", "1.0", "42");
        assert_eq!(d["filesUploadPath"], "datasets/d/tmp/1.0/42/dataset");
        let tx = new_transaction_id();
        assert!(
            tx.len() > 3 && tx.bytes().all(|b| b.is_ascii_digit()),
            "{tx}"
        );
        let v = timestamp_version();
        assert_eq!(v.len(), 23, "{v}");
        assert_eq!(v.matches('-').count(), 6, "{v}");
    }

    #[test]
    fn manifests_are_checked_against_the_uploads() {
        let up = vec![Uploaded {
            rel: "model/w.bin".into(),
            size: 3,
            sha256: "ab".into(),
        }];
        let m = |size: i64| json!({"createdDate": "x", "modelArtifacts": [{"path": "w.bin", "size": size, "sha256": "AB"}]});
        assert_eq!(check_manifest(Entity::Model, &m(3), &up), Ok(()));
        assert!(check_manifest(Entity::Model, &m(4), &up).is_err());
        assert!(check_manifest(Entity::Model, &json!("x"), &up).is_err());
        assert!(check_manifest(Entity::Model, &json!({"modelArtifacts": []}), &up).is_err());
        assert!(check_manifest(Entity::Dataset, &m(3), &up).is_err());
        for e in [Entity::Model, Entity::Dataset] {
            let err = check_manifest(e, &json!(1), &up).unwrap_err();
            assert!(!err.contains(e.manifest_file()), "{err}");
        }
    }
}
