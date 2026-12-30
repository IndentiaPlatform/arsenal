//! Build and release-bundle v2 indexing lists, and the per-repository Xray
//! configuration (plan task 2.3; REQ-XRAY-DATA-010, 011, 012, 125).
//!
//! - `POST /xray/api/v1/binMgr/builds` adds names; `GET|PUT
//!   /xray/api/v1/binMgr/<id>/builds` reads and replaces the list; `GET
//!   /xray/api/v2/binMgr/builds` is the object form. A deleted build keeps
//!   its entry. `GET /xray/api/v1/build_config/<build>` reads one build.
//! - `POST /xray/api/v1/binMgr/release_bundle_v2` adds the names of bundles
//!   that exist now (others are acknowledged, not kept); `GET|PUT
//!   /xray/api/v1/binMgr/<id>/release_bundle_v2` reads and replaces the
//!   list and its include/exclude patterns. Entries of deleted bundles are
//!   dropped.
//! - `GET /xray/api/v1/repos_config/<repo>` and `PUT
//!   /xray/api/v1/repos_config`: the retention (default 90 days); an
//!   advanced scanner flag is not entitled.
//!
//! Builds come from `compat_build_info`, bundles from `compat_lc_bundles`
//! (read only).

use std::collections::{BTreeSet, HashSet};

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::xray::binmgr::check_id;
use crate::compat::xray::wire::{info, parse_object, BodyError, XrayAdmin, PARSE_REQUEST};

/// The `info` of a build-list change.
pub const BUILDS_SET: &str = "Builds Names has been successfully set to index";
/// The `info` of a release-bundle-list change.
pub const BUNDLES_SET: &str = "Release Bundles Names has been successfully set to index";
/// The `info` of a `PUT repos_config`.
pub const REPOS_CONFIG_SET: &str = "Repository configuration has been updated successfully";
/// The retention of a repository without its own configuration.
pub const DEFAULT_RETENTION_DAYS: i64 = 90;

/// The pattern kinds stored in `compat_xr_index_patterns`.
const KIND_BUILDS: &str = "builds";
const KIND_RBV2: &str = "release_bundles_v2";

/// Advanced scanners of `repo_config` and their entitlement names.
const ADVANCED: [(&str, &str); 2] = [
    ("vuln_contextual_analysis", "Contextual Analysis"),
    ("exposures", "Exposures"),
];

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route("/xray/api/v1/binMgr/builds", post(add_builds))
        .route(
            "/xray/api/v1/binMgr/{id}/builds",
            get(read_builds).put(put_builds),
        )
        .route("/xray/api/v2/binMgr/builds", get(read_builds_v2))
        .route("/xray/api/v1/build_config/{name}", get(read_build_config))
        .route("/xray/api/v1/binMgr/release_bundle_v2", post(add_bundles))
        .route(
            "/xray/api/v1/binMgr/{id}/release_bundle_v2",
            get(read_bundles).put(put_bundles),
        )
        .route("/xray/api/v1/repos_config", put(put_repos_config))
        .route("/xray/api/v1/repos_config/{repo}", get(read_repos_config))
}

// ------------------------------------------------------------ pure rules ----

/// `*` (any run) and `?` (one character) glob match over the whole name.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Include/exclude patterns of one indexing kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Patterns {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

impl Patterns {
    /// A name is indexed by pattern when an include pattern matches it and
    /// no exclude pattern does.
    pub fn matches(&self, name: &str) -> bool {
        self.include.iter().any(|p| glob_match(p, name))
            && !self.exclude.iter().any(|p| glob_match(p, name))
    }
}

/// A string array field; `None` when absent or not an array of strings.
pub fn string_list(body: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    body.get(key)?
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// What an indexing request asks for: names and, when given, patterns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexRequest {
    pub names: Option<Vec<String>>,
    pub include: Option<Vec<String>>,
    pub exclude: Option<Vec<String>>,
}

impl IndexRequest {
    fn is_empty(&self) -> bool {
        self.names.is_none() && self.include.is_none() && self.exclude.is_none()
    }
}

/// Reads `{names}` or the configuration object `{<object_key>:{names,
/// include_patterns, exclude_patterns}}`, or the list form `{<list_key>:
/// [...], include_patterns, exclude_patterns}`. Nothing usable → `400
/// Failed to parse request`.
pub fn index_request(
    body: &Map<String, Value>,
    list_key: &str,
    object_key: &str,
) -> Result<IndexRequest, XrayError> {
    let from = |m: &Map<String, Value>, names_key: &str| IndexRequest {
        names: string_list(m, names_key),
        include: string_list(m, "include_patterns"),
        exclude: string_list(m, "exclude_patterns"),
    };
    let req = match body.get(object_key) {
        Some(Value::Object(o)) => from(o, "names"),
        _ => {
            let mut r = from(body, list_key);
            if r.names.is_none() {
                r.names = string_list(body, "names");
            }
            r
        }
    };
    if req.is_empty() {
        Err(XrayError::new(StatusCode::BAD_REQUEST, PARSE_REQUEST))
    } else {
        Ok(req)
    }
}

/// Splits builds into (indexed, non-indexed), both sorted. Indexed are the
/// listed names (known or not: a deleted build keeps its entry) and the
/// known builds a pattern selects.
pub fn split_builds(
    known: &[String],
    listed: &[String],
    patterns: &Patterns,
) -> (Vec<String>, Vec<String>) {
    let mut indexed: BTreeSet<String> = listed.iter().cloned().collect();
    indexed.extend(known.iter().filter(|b| patterns.matches(b)).cloned());
    let non: BTreeSet<String> = known
        .iter()
        .filter(|b| !indexed.contains(*b))
        .cloned()
        .collect();
    (indexed.into_iter().collect(), non.into_iter().collect())
}

/// The `[<rb repo>]/<bundle>` label of a release bundle v2.
pub fn bundle_label(repo: &str, name: &str) -> String {
    format!("[{repo}]/{name}")
}

/// The live bundles one requested name stands for: `[<repo>]/<name>` names
/// one, a bare name every repository's bundle of that name.
pub fn resolve_bundle<'a>(live: &'a [(String, String)], wanted: &str) -> Vec<&'a (String, String)> {
    let parsed = wanted
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]/"));
    live.iter()
        .filter(|(repo, name)| match parsed {
            Some((r, n)) => r == repo && n == name,
            None => name == wanted,
        })
        .collect()
}

/// Splits the live bundles into (indexed, non-indexed) labels, both sorted.
pub fn split_bundles(
    live: &[(String, String)],
    listed: &HashSet<(String, String)>,
    patterns: &Patterns,
) -> (Vec<String>, Vec<String>) {
    let mut indexed = BTreeSet::new();
    let mut non = BTreeSet::new();
    for b in live {
        let label = bundle_label(&b.0, &b.1);
        if listed.contains(b) || patterns.matches(&b.1) {
            indexed.insert(label);
        } else {
            non.insert(label);
        }
    }
    (indexed.into_iter().collect(), non.into_iter().collect())
}

/// The binary manager's indexing object of one kind.
pub fn config_object(names: &[String], patterns: &Patterns) -> Value {
    json!({
        "config_type": 0,
        "names": names,
        "include_patterns": patterns.include,
        "exclude_patterns": patterns.exclude,
    })
}

/// The stored `repo_config` with the default retention filled in.
pub fn repo_config_view(stored: Option<Value>) -> Value {
    let mut cfg = match stored {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    cfg.entry("retention_in_days")
        .or_insert(json!(DEFAULT_RETENTION_DAYS));
    Value::Object(cfg)
}

fn turned_on(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Object(m) => m.values().any(turned_on),
        _ => false,
    }
}

/// Checks a `PUT repos_config` body and returns `(repo_name, repo_config)`.
/// No repo name or a non-numeric retention → `400`; an advanced scanner
/// turned on → `403 <Feature> is not entitled`.
pub fn repo_config_request(body: &Map<String, Value>) -> Result<(String, Value), XrayError> {
    let bad = || XrayError::new(StatusCode::BAD_REQUEST, PARSE_REQUEST);
    let repo = body
        .get("repo_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(bad)?;
    let cfg = match body.get("repo_config") {
        Some(Value::Object(m)) => m.clone(),
        None | Some(Value::Null) => Map::new(),
        Some(_) => return Err(bad()),
    };
    if let Some(r) = cfg.get("retention_in_days") {
        if r.as_i64().filter(|d| *d >= 0).is_none() {
            return Err(bad());
        }
    }
    for (key, feature) in ADVANCED {
        if cfg.get(key).is_some_and(turned_on) {
            return Err(XrayError::new(
                StatusCode::FORBIDDEN,
                format!("{feature} is not entitled"),
            ));
        }
    }
    Ok((repo.to_owned(), repo_config_view(Some(Value::Object(cfg)))))
}

// ----------------------------------------------------------------- store ----

async fn load_patterns(db: &StorePool, kind: &str) -> arsenal_store::Result<Patterns> {
    let row: Option<(Value, Value)> = arsenal_store::query_as(
        "SELECT include_patterns, exclude_patterns FROM compat_xr_index_patterns WHERE kind = $1",
    )
    .bind(kind)
    .fetch_optional(db)
    .await?;
    let list = |v: Value| -> Vec<String> { serde_json::from_value(v).unwrap_or_default() };
    Ok(row
        .map(|(i, e)| Patterns {
            include: list(i),
            exclude: list(e),
        })
        .unwrap_or_default())
}

/// Stores the patterns a request names; absent ones stay as they are.
async fn save_patterns(
    db: &StorePool,
    kind: &str,
    req: &IndexRequest,
) -> arsenal_store::Result<()> {
    if req.include.is_none() && req.exclude.is_none() {
        return Ok(());
    }
    let cur = load_patterns(db, kind).await?;
    let include = req.include.clone().unwrap_or(cur.include);
    let exclude = req.exclude.clone().unwrap_or(cur.exclude);
    arsenal_store::query(
        "INSERT INTO compat_xr_index_patterns (kind, include_patterns, exclude_patterns) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (kind) DO UPDATE SET include_patterns = EXCLUDED.include_patterns, \
             exclude_patterns = EXCLUDED.exclude_patterns, updated_at = now()",
    )
    .bind(kind)
    .bind(json!(include))
    .bind(json!(exclude))
    .execute(db)
    .await?;
    Ok(())
}

async fn known_builds(db: &StorePool) -> arsenal_store::Result<Vec<String>> {
    arsenal_store::query_scalar("SELECT DISTINCT name FROM compat_build_info ORDER BY name")
        .fetch_all(db)
        .await
}

async fn listed_builds(db: &StorePool) -> arsenal_store::Result<Vec<String>> {
    arsenal_store::query_scalar("SELECT name FROM compat_xr_index_builds ORDER BY name")
        .fetch_all(db)
        .await
}

/// Adds build names, or (with `replace`) makes them the whole list.
async fn store_builds(
    db: &StorePool,
    names: &[String],
    replace: bool,
) -> arsenal_store::Result<()> {
    let mut tx = db.begin().await?;
    if replace {
        arsenal_store::query("DELETE FROM compat_xr_index_builds")
            .execute(&mut *tx)
            .await?;
    }
    arsenal_store::query(
        "INSERT INTO compat_xr_index_builds (name) SELECT DISTINCT unnest($1::text[]) \
         ON CONFLICT (name) DO NOTHING",
    )
    .bind(names)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// The bundles that exist now, as `(repository_key, name)`.
async fn live_bundles(db: &StorePool) -> arsenal_store::Result<Vec<(String, String)>> {
    arsenal_store::query_as(
        "SELECT DISTINCT repository_key, name FROM compat_lc_bundles \
          WHERE deleted_at IS NULL ORDER BY repository_key, name",
    )
    .fetch_all(db)
    .await
}

/// The listed bundles, after dropping the entries of deleted bundles.
async fn listed_bundles(db: &StorePool) -> arsenal_store::Result<HashSet<(String, String)>> {
    arsenal_store::query(
        "DELETE FROM compat_xr_index_rbv2 r WHERE NOT EXISTS ( \
             SELECT 1 FROM compat_lc_bundles b WHERE b.deleted_at IS NULL \
                AND b.repository_key = r.repository_key AND b.name = r.name)",
    )
    .execute(db)
    .await?;
    let rows: Vec<(String, String)> =
        arsenal_store::query_as("SELECT repository_key, name FROM compat_xr_index_rbv2")
            .fetch_all(db)
            .await?;
    Ok(rows.into_iter().collect())
}

/// Adds the bundles the names resolve to, or (with `replace`) makes them
/// the whole list. Names without a live bundle are not kept.
async fn store_bundles(
    db: &StorePool,
    names: &[String],
    replace: bool,
) -> arsenal_store::Result<()> {
    let live = live_bundles(db).await?;
    let (repos, keys): (Vec<String>, Vec<String>) = names
        .iter()
        .flat_map(|n| resolve_bundle(&live, n))
        .cloned()
        .unzip();
    let mut tx = db.begin().await?;
    if replace {
        arsenal_store::query("DELETE FROM compat_xr_index_rbv2")
            .execute(&mut *tx)
            .await?;
    }
    arsenal_store::query(
        "INSERT INTO compat_xr_index_rbv2 (repository_key, name) \
         SELECT DISTINCT * FROM unnest($1::text[], $2::text[]) \
         ON CONFLICT (repository_key, name) DO NOTHING",
    )
    .bind(&repos)
    .bind(&keys)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Whether build `name` is selected for indexing: listed by name, or
/// selected by the build patterns (plan task 5.4).
pub async fn build_indexed(db: &StorePool, name: &str) -> arsenal_store::Result<bool> {
    if listed_builds(db).await?.iter().any(|b| b == name) {
        return Ok(true);
    }
    Ok(load_patterns(db, KIND_BUILDS).await?.matches(name))
}

/// Whether the release bundle v2 `name` of repository `repo` is selected
/// for indexing: listed, or selected by the bundle patterns (plan task 5.5).
pub async fn bundle_indexed(db: &StorePool, repo: &str, name: &str) -> arsenal_store::Result<bool> {
    if listed_bundles(db)
        .await?
        .contains(&(repo.to_string(), name.to_string()))
    {
        return Ok(true);
    }
    Ok(load_patterns(db, KIND_RBV2).await?.matches(name))
}

/// The `indexed_builds` and `indexed_release_bundles_v2` objects of the
/// binary manager (v2 form).
pub async fn manager_configs(db: &StorePool) -> arsenal_store::Result<(Value, Value)> {
    let builds = config_object(
        &listed_builds(db).await?,
        &load_patterns(db, KIND_BUILDS).await?,
    );
    let rb: Vec<String> = listed_bundles(db)
        .await?
        .into_iter()
        .map(|(_, n)| n)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let rbv2 = config_object(&rb, &load_patterns(db, KIND_RBV2).await?);
    Ok((builds, rbv2))
}

// -------------------------------------------------------------- handlers ----

fn internal(e: impl std::fmt::Display) -> XrayError {
    tracing::warn!(error = %e, "compat xray indexing lists failed");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

fn respond(r: Result<Response, XrayError>) -> Response {
    r.unwrap_or_else(IntoResponse::into_response)
}

async fn build_split(db: &StorePool) -> Result<(Vec<String>, Vec<String>), XrayError> {
    let known = known_builds(db).await.map_err(internal)?;
    let listed = listed_builds(db).await.map_err(internal)?;
    let patterns = load_patterns(db, KIND_BUILDS).await.map_err(internal)?;
    Ok(split_builds(&known, &listed, &patterns))
}

async fn add_builds(State(state): State<SharedState>, _a: XrayAdmin, body: Bytes) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            let req = index_request(&body, "indexed_builds", "indexed_builds")?;
            store_builds(&state.db, req.names.as_deref().unwrap_or(&[]), false)
                .await
                .map_err(internal)?;
            save_patterns(&state.db, KIND_BUILDS, &req)
                .await
                .map_err(internal)?;
            Ok(info(StatusCode::OK, BUILDS_SET))
        }
        .await,
    )
}

async fn read_builds(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Path(id): Path<String>,
) -> Response {
    respond(
        async {
            check_id(&id)?;
            let (indexed, non) = build_split(&state.db).await?;
            Ok(Json(json!({"indexed_builds": indexed, "non_indexed_builds": non})).into_response())
        }
        .await,
    )
}

async fn put_builds(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    respond(
        async {
            check_id(&id)?;
            let body = parse_object(&body, BodyError::Request)?;
            let names = string_list(&body, "indexed_builds")
                .ok_or_else(|| XrayError::new(StatusCode::BAD_REQUEST, PARSE_REQUEST))?;
            store_builds(&state.db, &names, true)
                .await
                .map_err(internal)?;
            Ok(info(StatusCode::OK, BUILDS_SET))
        }
        .await,
    )
}

async fn read_builds_v2(State(state): State<SharedState>, _a: XrayAdmin) -> Response {
    respond(
        async {
            let (indexed, non) = build_split(&state.db).await?;
            let objs = |v: Vec<String>| -> Vec<Value> {
                v.into_iter().map(|b| json!({"build_name": b})).collect()
            };
            Ok(Json(json!({
                "indexed_builds": objs(indexed),
                "non_indexed_builds": objs(non),
            }))
            .into_response())
        }
        .await,
    )
}

async fn read_build_config(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Path(name): Path<String>,
) -> Response {
    respond(
        async {
            let (indexed, non) = build_split(&state.db).await?;
            if !indexed.contains(&name) && !non.contains(&name) {
                return Err(XrayError::new(
                    StatusCode::NOT_FOUND,
                    format!("Not found build name {name}"),
                ));
            }
            Ok(Json(json!({
                "build_name": name,
                "build_config": {"retention_in_days": DEFAULT_RETENTION_DAYS},
            }))
            .into_response())
        }
        .await,
    )
}

async fn bundle_doc(db: &StorePool) -> Result<Value, XrayError> {
    let live = live_bundles(db).await.map_err(internal)?;
    let listed = listed_bundles(db).await.map_err(internal)?;
    let patterns = load_patterns(db, KIND_RBV2).await.map_err(internal)?;
    let (indexed, non) = split_bundles(&live, &listed, &patterns);
    Ok(json!({
        "indexed_release_bundle_v2": indexed,
        "non_indexed_release_bundle_v2": non,
        "include_patterns": patterns.include,
        "exclude_patterns": patterns.exclude,
    }))
}

async fn add_bundles(State(state): State<SharedState>, _a: XrayAdmin, body: Bytes) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            let req = index_request(
                &body,
                "indexed_release_bundle_v2",
                "indexed_release_bundles_v2",
            )?;
            store_bundles(&state.db, req.names.as_deref().unwrap_or(&[]), false)
                .await
                .map_err(internal)?;
            save_patterns(&state.db, KIND_RBV2, &req)
                .await
                .map_err(internal)?;
            Ok(info(StatusCode::OK, BUNDLES_SET))
        }
        .await,
    )
}

async fn read_bundles(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Path(id): Path<String>,
) -> Response {
    respond(
        async {
            check_id(&id)?;
            Ok(Json(bundle_doc(&state.db).await?).into_response())
        }
        .await,
    )
}

async fn put_bundles(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    respond(
        async {
            check_id(&id)?;
            let body = parse_object(&body, BodyError::Request)?;
            let req = index_request(
                &body,
                "indexed_release_bundle_v2",
                "indexed_release_bundles_v2",
            )?;
            if let Some(names) = &req.names {
                store_bundles(&state.db, names, true)
                    .await
                    .map_err(internal)?;
            }
            save_patterns(&state.db, KIND_RBV2, &req)
                .await
                .map_err(internal)?;
            Ok(info(StatusCode::OK, BUNDLES_SET))
        }
        .await,
    )
}

async fn repo_id(db: &StorePool, key: &str) -> Result<Uuid, XrayError> {
    arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
        .bind(key)
        .fetch_optional(db)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            XrayError::new(
                StatusCode::NOT_FOUND,
                format!("Repository {key} was not found"),
            )
        })
}

async fn read_repos_config(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    Path(repo): Path<String>,
) -> Response {
    respond(
        async {
            let id = repo_id(&state.db, &repo).await?;
            let stored: Option<Value> = arsenal_store::query_scalar(
                "SELECT config FROM compat_xr_repos_config WHERE repository_id = $1",
            )
            .bind(id)
            .fetch_optional(&state.db)
            .await
            .map_err(internal)?;
            Ok(
                Json(json!({"repo_name": repo, "repo_config": repo_config_view(stored)}))
                    .into_response(),
            )
        }
        .await,
    )
}

async fn put_repos_config(
    State(state): State<SharedState>,
    _a: XrayAdmin,
    body: Bytes,
) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            let (repo, cfg) = repo_config_request(&body)?;
            let id = repo_id(&state.db, &repo).await?;
            arsenal_store::query(
                "INSERT INTO compat_xr_repos_config (repository_id, config) VALUES ($1, $2) \
                 ON CONFLICT (repository_id) DO UPDATE SET config = EXCLUDED.config, \
                     updated_at = now()",
            )
            .bind(id)
            .bind(&cfg)
            .execute(&state.db)
            .await
            .map_err(internal)?;
            Ok(info(StatusCode::OK, REPOS_CONFIG_SET))
        }
        .await,
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn globs_match_whole_names() {
        assert!(glob_match("rb-*", "rb-1"));
        assert!(glob_match("*", ""));
        assert!(glob_match("a?c", "abc"));
        assert!(glob_match("*-x-*", "a-x-b"));
        assert!(!glob_match("rb-*", "xrb-1"));
        assert!(!glob_match("a?c", "ac"));
        assert!(!glob_match("abc", "abcd"));
    }

    #[test]
    fn patterns_need_an_include_and_no_exclude() {
        let p = Patterns {
            include: s(&["app-*"]),
            exclude: s(&["app-test*"]),
        };
        assert!(p.matches("app-web"));
        assert!(!p.matches("app-test1"));
        assert!(!p.matches("other"));
        assert!(!Patterns::default().matches("x"));
    }

    #[test]
    fn index_requests_take_every_documented_form() {
        let r = index_request(&obj(json!({"names":["a"]})), "l", "o").unwrap();
        assert_eq!(r.names, Some(s(&["a"])));
        let r = index_request(
            &obj(json!({"o":{"names":["b"],"include_patterns":["x*"]},"project":"p"})),
            "l",
            "o",
        )
        .unwrap();
        assert_eq!(r.names, Some(s(&["b"])));
        assert_eq!(r.include, Some(s(&["x*"])));
        assert_eq!(r.exclude, None);
        let r = index_request(&obj(json!({"l":["c"],"exclude_patterns":[]})), "l", "o").unwrap();
        assert_eq!(r.names, Some(s(&["c"])));
        assert_eq!(r.exclude, Some(vec![]));
        for bad in [json!({}), json!({"names":"a"}), json!({"names":[1]})] {
            let e = index_request(&obj(bad.clone()), "l", "o").unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad}");
            assert_eq!(e.message, PARSE_REQUEST);
        }
    }

    #[test]
    fn builds_split_keeps_stale_names_and_pattern_matches() {
        let known = s(&["b1", "b2", "app-1"]);
        let p = Patterns {
            include: s(&["app-*"]),
            exclude: vec![],
        };
        let (i, n) = split_builds(&known, &s(&["gone", "b1"]), &p);
        assert_eq!(i, s(&["app-1", "b1", "gone"]));
        assert_eq!(n, s(&["b2"]));
    }

    #[test]
    fn bundles_resolve_by_label_or_bare_name() {
        let live = vec![
            ("rbv2".to_owned(), "a".to_owned()),
            ("p-rbv2".to_owned(), "a".to_owned()),
            ("rbv2".to_owned(), "b".to_owned()),
        ];
        assert_eq!(resolve_bundle(&live, "a").len(), 2);
        assert_eq!(resolve_bundle(&live, "[p-rbv2]/a"), vec![&live[1]]);
        assert!(resolve_bundle(&live, "missing").is_empty());
        assert!(resolve_bundle(&live, "[x]/a").is_empty());
        let listed: HashSet<_> = [live[2].clone()].into_iter().collect();
        let p = Patterns {
            include: s(&["a"]),
            exclude: vec![],
        };
        let (i, n) = split_bundles(&live, &listed, &p);
        assert_eq!(i, s(&["[p-rbv2]/a", "[rbv2]/a", "[rbv2]/b"]));
        assert!(n.is_empty());
        let (i, n) = split_bundles(&live, &listed, &Patterns::default());
        assert_eq!(i, s(&["[rbv2]/b"]));
        assert_eq!(n, s(&["[p-rbv2]/a", "[rbv2]/a"]));
    }

    #[test]
    fn config_objects_carry_names_and_patterns() {
        let p = Patterns {
            include: s(&["x*"]),
            exclude: vec![],
        };
        let o = config_object(&s(&["n"]), &p);
        assert_eq!(o["config_type"], 0);
        assert_eq!(o["names"], json!(["n"]));
        assert_eq!(o["include_patterns"], json!(["x*"]));
        assert_eq!(o["exclude_patterns"], json!([]));
    }

    #[test]
    fn repo_config_defaults_to_ninety_days() {
        assert_eq!(
            repo_config_view(None),
            json!({"retention_in_days": DEFAULT_RETENTION_DAYS})
        );
        assert_eq!(
            repo_config_view(Some(json!({"retention_in_days": 30}))),
            json!({"retention_in_days": 30})
        );
    }

    #[test]
    fn repo_config_requests_are_checked() {
        let (r, c) = repo_config_request(&obj(
            json!({"repo_name":"r","repo_config":{"retention_in_days":30}}),
        ))
        .unwrap();
        assert_eq!(r, "r");
        assert_eq!(c["retention_in_days"], 30);
        let (_, c) = repo_config_request(&obj(json!({"repo_name":"r"}))).unwrap();
        assert_eq!(c["retention_in_days"], DEFAULT_RETENTION_DAYS);
        let (_, c) = repo_config_request(&obj(
            json!({"repo_name":"r","repo_config":{"vuln_contextual_analysis":false}}),
        ))
        .unwrap();
        assert_eq!(c["vuln_contextual_analysis"], false);
        for bad in [
            json!({}),
            json!({"repo_name":""}),
            json!({"repo_name":"r","repo_config":[]}),
            json!({"repo_name":"r","repo_config":{"retention_in_days":"x"}}),
            json!({"repo_name":"r","repo_config":{"retention_in_days":-1}}),
        ] {
            let e = repo_config_request(&obj(bad.clone())).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad}");
        }
        let e = repo_config_request(&obj(
            json!({"repo_name":"r","repo_config":{"retention_in_days":30,"vuln_contextual_analysis":true}}),
        ))
        .unwrap_err();
        assert_eq!(e.status, StatusCode::FORBIDDEN);
        assert_eq!(e.message, "Contextual Analysis is not entitled");
        let e = repo_config_request(&obj(
            json!({"repo_name":"r","repo_config":{"exposures":{"scanners_category":{"secrets":true}}}}),
        ))
        .unwrap_err();
        assert_eq!(e.message, "Exposures is not entitled");
    }
}
