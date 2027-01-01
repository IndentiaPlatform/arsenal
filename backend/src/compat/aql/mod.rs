//! `POST /artifactory/api/search/aql` (PLAN phase 4, REQ-CLI-014..022,
//! DEEP-REST-011).
//!
//! The query text is parsed by [`parser`] and evaluated by [`eval`], both
//! pure. This module only loads the candidate items: the live files of the
//! repositories the caller may read (pruned by the query's `repo` criteria),
//! their `compat_properties`, the folders derived from the file paths and,
//! when the query names a build, the published builds' checksums.

pub mod dates;
pub mod domain_load;
pub mod domain_rows;
pub mod domains;
pub mod eval;
pub mod fields_ext;
pub mod mutate;
pub mod oci;
pub mod parser;

use std::collections::{BTreeMap, HashMap};

use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{header, HeaderMap},
    response::{IntoResponse, Response},
    routing::post,
    Extension, Router,
};
use uuid::Uuid;

use crate::api::SharedState;

use super::access_tokens::presented_secret;
use super::auth::{CompatAuthState, CompatUser};
use super::builds::BuildViewer;
use super::error::ArtifactoryError;
use eval::{Build, Item};
use parser::Criteria;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// Upper bound of the repositories, files, property rows and build rows one
/// query reads (R26). A query that would read more is refused, never
/// answered from a partial load (R36): each load asks for one row more than
/// its cap and refuses the query on that extra row. Files and properties are
/// loaded (and capped) by [`super::items`].
const REPO_CAP: i64 = 100_000;
const BUILD_ROW_CAP: i64 = 200_000;

/// Queries loaded and evaluated at once, and how long one waits for a slot
/// before it is refused (R26: AQL evaluation is CPU- and memory-bound).
const AQL_CONCURRENCY: usize = 4;
const AQL_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

static AQL_PERMITS: once_cell::sync::Lazy<std::sync::Arc<tokio::sync::Semaphore>> =
    once_cell::sync::Lazy::new(|| {
        std::sync::Arc::new(tokio::sync::Semaphore::new(AQL_CONCURRENCY))
    });

/// A slot of `permits`, or `503` after `wait` (R26). The permit is owned so
/// it can outlive the request future (R35).
async fn acquire_slot(
    permits: &std::sync::Arc<tokio::sync::Semaphore>,
    wait: std::time::Duration,
) -> ApiResult<tokio::sync::OwnedSemaphorePermit> {
    tokio::time::timeout(wait, permits.clone().acquire_owned())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            ArtifactoryError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "Too many concurrent AQL queries, try again later",
            )
        })
}

/// Runs `work` on the blocking pool holding `permit` until it returns (R35):
/// when the caller disconnects the request future is dropped, but the
/// evaluation keeps running and so keeps its slot.
async fn evaluate<T: Send + 'static>(
    permit: tokio::sync::OwnedSemaphorePermit,
    work: impl FnOnce() -> T + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|e| crate::error::AppError::Internal(format!("AQL evaluation failed: {e}")).into())
}

/// `AND` every pattern of `$n` (a `text[]`) holds for `expr`; an empty array
/// filters nothing.
pub(super) fn all_like(expr: &str, n: u32) -> String {
    format!("(SELECT bool_and({expr} LIKE p) FROM unnest(${n}::text[]) p) IS NOT FALSE")
}

/// The AQL route, mounted by [`super::router`] behind the compat auth
/// (anonymous callers get `401`, REQ-CLI-021). `auth` resolves the
/// caller's build visibility (R33).
pub fn routes(auth: CompatAuthState) -> Router<SharedState> {
    Router::new()
        .route("/artifactory/api/search/aql", post(search))
        .layer(Extension(auth))
}

/// The query text: the body, or the `query` URL parameter when the body is
/// blank (DEEP-REST-011). Any content type is accepted (REQ-CLI-014).
pub fn query_text(body: &[u8], params: &HashMap<String, String>) -> ApiResult<String> {
    let body = std::str::from_utf8(body)
        .map_err(|_| ArtifactoryError::bad_request("AQL query is not valid UTF-8"))?;
    let text = if body.trim().is_empty() {
        params.get("query").map(String::as_str).unwrap_or("")
    } else {
        body
    };
    if text.trim().is_empty() {
        return Err(ArtifactoryError::bad_request("AQL query is missing"));
    }
    Ok(text.to_string())
}

/// REQ-AF-SEARCH-015: an AQL text sent as `application/json` is `415`, as
/// on the original. Any other content type (or none, as the CLI sends) is
/// read as AQL text (REQ-CLI-014).
fn refuse_json_body(headers: &HeaderMap) -> ApiResult<()> {
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"));
    if json {
        return Err(ArtifactoryError::new(
            axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unsupported Media Type",
        ));
    }
    Ok(())
}

fn mentions_build(c: &Criteria) -> bool {
    match c {
        Criteria::And(all) | Criteria::Or(all) | Criteria::Msp(all) => {
            all.iter().any(mentions_build)
        }
        Criteria::Cmp(s, ..) => s.is_build(),
    }
}

pub(super) fn exceeds(count: i64, cap: i64) -> bool {
    count > cap
}

pub(super) fn too_broad(cap: i64, what: &str) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!(
        "AQL query reads more than {cap} {what}; narrow it with repo, path, name or build criteria"
    ))
}

pub(super) fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    crate::error::AppError::Database(e.to_string()).into()
}

async fn search(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    refuse_json_body(&headers)?;
    let text = query_text(&body, &params)?;
    let (text, transitive_rows) = super::later::aql_ext::intercept(&state, &user, text).await?; // H5
    let mut q = parser::parse(&text).map_err(ArtifactoryError::bad_request)?;
    if matches!(q.action, parser::Action::Update { .. }) {
        return mutate::update(&state, &auth, &user, &headers, &q).await;
    }
    if q.domain != parser::Domain::Items {
        return domain_load::search(&state, &auth, &user, &headers, &q).await;
    }
    // REQ-AF-SEARCH-016: a non-admin's rows must say where they live.
    if !user.is_admin && !parser::returns_identity(&q) {
        return Err(ArtifactoryError::bad_request(
            parser::IDENTITY_FIELDS_MESSAGE,
        ));
    }
    // REQ-AF-SEARCH-017: a virtual key in `repo` reads its members.
    q.criteria = fields_ext::expand_virtuals(&state.db, q.criteria).await;
    let scope = item_scope(&state, &auth, &user, &headers, &q.criteria).await?;
    // R35: held across the loads and moved into the evaluation, so a
    // disconnect does not free the slot while the evaluation still runs.
    let permit = acquire_slot(&AQL_PERMITS, AQL_WAIT).await?;
    let push = eval::pushdown(&q.criteria);
    let mut items = load_items(&state, &scope, &push).await?;
    // H5
    items.extend(transitive_rows);
    // OCI container repositories store their files in the registry layout
    // (tools wave): their items are spliced in for the repositories the
    // caller reads as a whole (a path-scoped grant never sees them).
    let whole: HashMap<Uuid, String> = scope
        .repos
        .iter()
        .filter(|(_, (_, s))| matches!(s, super::items::RepoScope::Whole))
        .map(|(id, (key, _))| (*id, key.clone()))
        .collect();
    let mut items = oci::with_container_layout(&state, &whole, &q.criteria, items).await?;
    // Stats are loaded after the OCI items are spliced in, so container
    // files get their download stats too with `include("stat.*")`.
    let included = q.include.as_ref().map_or(&[][..], |i| &i.fields[..]);
    if fields_ext::needs_stats(&q.criteria, included) {
        load_stats(&state, &scope, &mut items).await?;
    }
    let builds = if mentions_build(&q.criteria) {
        // R33: build criteria see only the builds the caller may read.
        let viewer =
            match super::builds::viewer(&state, &auth, &user, presented_secret(&headers)).await {
                Ok(v) => v,
                Err(refusal) => return Ok(refusal),
            };
        load_builds(&state, &push, &viewer).await?
    } else {
        Vec::new()
    };
    let body = evaluate(permit, move || eval::body(&eval::run(&q, items, &builds))).await?;
    Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response())
}

/// The items `criteria` can match that the caller may read: the
/// candidate repositories pruned by the criteria, path-scoped where a
/// permission target scopes them (REQ-AF-SEARCH-016).
pub(super) async fn item_scope(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &crate::api::middleware::auth::AuthExtension,
    headers: &HeaderMap,
    criteria: &Criteria,
) -> ApiResult<super::items::ReadScope> {
    // R15: a repository-scoped token confines even an admin, and never
    // widens what the user may read.
    let wanted = |key: &str| !key.starts_with('~') && eval::repo_may_match(criteria, key);
    let keys: Vec<(Uuid, String)> = candidate_repos(state, user, criteria)
        .await?
        .into_iter()
        .filter(|(_, key)| wanted(key))
        .collect();
    // Repositories readable only on the paths of a path-scoped permission
    // target (REQ-AF-SEARCH-016): [`super::items`] filters their files.
    let named = eval::named_repos(criteria);
    let groups_only = match presented_secret(headers) {
        Some(secret) => {
            super::access_tokens::narrowed_groups(&state.db, &auth.auth_service, &secret).await
        }
        None => None,
    };
    Ok(
        super::items::read_scope(state, Some(user), keys, groups_only, |key| {
            wanted(key) && named.as_ref().is_none_or(|n| n.contains(key))
        })
        .await,
    )
}

/// The readable repositories the query can touch, as `(id, key)`. A query
/// that names its repositories ([`eval::named_repos`]) loads just those, so
/// the repository cap only refuses a query that could read the whole
/// listing (R36), never a `"repo":"x"` one on a large instance (R44, B6).
async fn candidate_repos(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    criteria: &Criteria,
) -> ApiResult<Vec<(Uuid, String)>> {
    if let Some(named) = eval::named_repos(criteria) {
        let named: Vec<String> = named.into_iter().collect();
        return Ok(crate::compat::auth::readable_repos_named(state, Some(user), &named).await?);
    }
    let (repos, listed) =
        crate::compat::auth::readable_repos_counted(state, Some(user), REPO_CAP).await?;
    if exceeds(listed, REPO_CAP) {
        return Err(too_broad(REPO_CAP, "repositories"));
    }
    Ok(repos.into_iter().map(|r| (r.id, r.key)).collect())
}

/// Files, folders and properties of the given repositories, loaded by the
/// shared [`super::items::load`] (one permission rule for AQL, the REST
/// searches and the storage API). `push` narrows the rows in SQL (R26).
pub(super) async fn load_items(
    state: &SharedState,
    scope: &super::items::ReadScope,
    push: &eval::Pushdown,
) -> ApiResult<Vec<Item>> {
    let filter = super::items::ItemFilter {
        path_like: push.path.clone(),
        name_like: push.name.clone(),
        ..Default::default()
    };
    Ok(super::items::load(&state.db, scope, &filter)
        .await?
        .into_iter()
        .map(|i| i.item)
        .collect())
}

/// The download counters of the loaded files (REQ-AF-SEARCH-008), read in
/// one batch from the plan 1.4 statistics; folders stay never downloaded.
pub(super) async fn load_stats(
    state: &SharedState,
    scope: &super::items::ReadScope,
    items: &mut [Item],
) -> ApiResult<()> {
    let ids: HashMap<&str, Uuid> = scope
        .repos
        .iter()
        .map(|(id, (key, _))| (key.as_str(), *id))
        .collect();
    let key_of = |i: &Item| -> Option<super::storage_ext::stats::ItemKey> {
        if i.folder {
            return None;
        }
        Some((*ids.get(i.repo.as_str())?, super::items::full_path(i)))
    };
    let keys: Vec<_> = items.iter().filter_map(key_of).collect();
    let mut stats = super::storage_ext::stats::load(&state.db, &keys)
        .await
        .map_err(db_err)?;
    for item in items.iter_mut() {
        if let Some(k) = key_of(item) {
            item.ext.stats = stats.remove(&k);
        }
    }
    Ok(())
}

/// Every published build with its artifacts' checksums (REQ-CLI-022): the
/// fork's builds and the build-info published through `api/build` (whose
/// number need not be an integer).
/// `push` narrows the build names in SQL. The rows are streamed and only the
/// builds `viewer` sees are kept (R33); more than [`BUILD_ROW_CAP`] *visible*
/// rows refuse the query (R26, R36), so whether a query is refused tells
/// nothing about builds the caller cannot read (R44, B5). The `UNION`
/// already makes the database read every matching row, so dropping the SQL
/// `LIMIT` adds transfer only; memory stays bounded by the visible cap.
async fn load_builds(
    state: &SharedState,
    push: &eval::Pushdown,
    viewer: &BuildViewer,
) -> ApiResult<Vec<Build>> {
    use futures::TryStreamExt;
    let sql = format!(
        "SELECT name, number, sha256, owner, dep FROM ( \
           SELECT b.name, b.build_number::text AS number, ba.checksum_sha256 AS sha256, \
                  b.created_by AS owner, false AS dep \
           FROM builds b JOIN build_artifacts ba ON ba.build_id = b.id \
           UNION \
           SELECT c.name, c.number, lower(a->>'sha256'), c.created_by, false \
           FROM compat_build_info c, \
             jsonb_array_elements(CASE jsonb_typeof(c.body->'modules') \
               WHEN 'array' THEN c.body->'modules' ELSE '[]'::jsonb END) m, \
             jsonb_array_elements(CASE jsonb_typeof(m->'artifacts') \
               WHEN 'array' THEN m->'artifacts' ELSE '[]'::jsonb END) a \
           WHERE a->>'sha256' IS NOT NULL \
           UNION \
           SELECT c.name, c.number, lower(COALESCE(d->>'sha256', d->>'sha1')), \
                  c.created_by, true \
           FROM compat_build_info c, \
             jsonb_array_elements(CASE jsonb_typeof(c.body->'modules') \
               WHEN 'array' THEN c.body->'modules' ELSE '[]'::jsonb END) m, \
             jsonb_array_elements(CASE jsonb_typeof(m->'dependencies') \
               WHEN 'array' THEN m->'dependencies' ELSE '[]'::jsonb END) d \
           WHERE COALESCE(d->>'sha256', d->>'sha1') IS NOT NULL \
         ) rows WHERE {}",
        all_like("name", 1)
    );
    let mut rows = arsenal_store::query_as::<_, BuildChecksum>(arsenal_store::AssertSqlSafe(sql))
        .bind(&push.build_name)
        .fetch(&state.db);
    let mut visible = VisibleRows::new(viewer, BUILD_ROW_CAP);
    while let Some(row) = rows.try_next().await.map_err(db_err)? {
        visible.push(row)?;
    }
    Ok(visible_builds(viewer, visible.rows))
}

/// The build rows a viewer may read, refused past `cap` of them: hidden rows
/// are dropped before they count (R44, B5).
struct VisibleRows<'a> {
    viewer: &'a BuildViewer,
    cap: i64,
    rows: Vec<BuildChecksum>,
}

impl<'a> VisibleRows<'a> {
    fn new(viewer: &'a BuildViewer, cap: i64) -> Self {
        VisibleRows {
            viewer,
            cap,
            rows: Vec::new(),
        }
    }

    fn push(&mut self, row: BuildChecksum) -> ApiResult<()> {
        let (name, number, _, owner, _) = &row;
        if !self.viewer.sees(name, number, *owner) {
            return Ok(());
        }
        self.rows.push(row);
        if exceeds(self.rows.len() as i64, self.cap) {
            return Err(too_broad(self.cap, "build artifact rows"));
        }
        Ok(())
    }
}

/// One build checksum row: `(name, number, checksum, created_by, dep)`;
/// `dep` marks a dependency's checksum (sha256, else sha1).
type BuildChecksum = (String, String, String, Option<Uuid>, bool);

/// The builds of `rows` that `viewer` may read, each with its checksums. A
/// build hidden from the caller matches no `artifact.module.build.*`
/// criterion (R33), as it is absent from `GET /api/build`.
fn visible_builds(viewer: &BuildViewer, rows: Vec<BuildChecksum>) -> Vec<Build> {
    let mut by_build: BTreeMap<(String, String), Build> = BTreeMap::new();
    for (name, number, sum, owner, dep) in rows {
        if !viewer.sees(&name, &number, owner) {
            continue;
        }
        let b = by_build
            .entry((name.clone(), number.clone()))
            .or_insert_with(|| Build {
                name,
                number,
                ..Default::default()
            });
        let set = if dep { &mut b.deps } else { &mut b.checksums };
        set.insert(sum.trim().to_string());
    }
    by_build.into_values().collect()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    /// R35: dropping the request future (a disconnect) does not free the
    /// slot while the evaluation runs; it frees when the evaluation ends.
    #[tokio::test]
    async fn a_dropped_request_keeps_its_slot_until_evaluation_ends() {
        let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let permit = acquire_slot(&permits, std::time::Duration::from_millis(10))
            .await
            .expect("a free slot");
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let request = tokio::spawn(evaluate(permit, move || {
            started_tx.send(()).unwrap();
            go_rx.recv().unwrap();
            let _ = done_tx.send(());
        }));
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert_eq!(permits.available_permits(), 0, "slot held after disconnect");
        let refused = acquire_slot(&permits, std::time::Duration::from_millis(20)).await;
        assert_eq!(
            refused.err().map(|e| e.status),
            Some(axum::http::StatusCode::SERVICE_UNAVAILABLE)
        );
        go_tx.send(()).unwrap();
        done_rx.await.unwrap();
        let again = acquire_slot(&permits, std::time::Duration::from_secs(5)).await;
        assert!(again.is_ok(), "slot freed once the evaluation ends");
    }

    #[tokio::test]
    async fn evaluate_returns_the_work_result_and_frees_the_slot() {
        let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let permit = acquire_slot(&permits, std::time::Duration::from_millis(10))
            .await
            .unwrap();
        assert_eq!(evaluate(permit, || 7).await.unwrap(), 7);
        assert_eq!(permits.available_permits(), 1);
    }

    #[test]
    fn build_criteria_see_only_visible_builds() {
        let me = Uuid::new_v4();
        let other = Uuid::new_v4();
        let rows = || -> Vec<BuildChecksum> {
            vec![
                ("mine".into(), "1".into(), " aa ".into(), Some(me), false),
                ("mine".into(), "1".into(), "ff".into(), Some(me), true),
                ("theirs".into(), "1".into(), "bb".into(), Some(other), false),
                ("theirs".into(), "1".into(), "cc".into(), Some(other), false),
                (
                    "granted".into(),
                    "7".into(),
                    "dd".into(),
                    Some(other),
                    false,
                ),
                ("orphan".into(), "2".into(), "ee".into(), None, false),
            ]
        };
        let names = |v: &BuildViewer| -> Vec<String> {
            visible_builds(v, rows())
                .into_iter()
                .map(|b| format!("{}/{}", b.name, b.number))
                .collect()
        };
        let plain = BuildViewer {
            user_id: me,
            ..Default::default()
        };
        assert_eq!(names(&plain), ["mine/1"], "a reader sees only its own");
        let granted = BuildViewer {
            user_id: me,
            sections: vec![crate::compat::security::permissions::Section {
                include: vec!["granted/**".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(names(&granted), ["granted/7", "mine/1"]);
        let admin = BuildViewer {
            user_id: me,
            admin: true,
            ..Default::default()
        };
        assert_eq!(names(&admin).len(), 4, "an admin sees every build");
        let theirs = visible_builds(&admin, rows())
            .into_iter()
            .find(|b| b.name == "theirs")
            .unwrap();
        assert_eq!(theirs.checksums.len(), 2, "rows of one build merge");
        let mine = visible_builds(&plain, rows()).remove(0);
        assert!(mine.checksums.contains("aa"), "checksums are trimmed");
        assert!(
            !mine.checksums.contains("ff"),
            "dependencies are kept apart"
        );
        assert!(mine.deps.contains("ff"));
    }

    /// R44 (B5): hidden build rows never count against the cap, so a refusal
    /// says nothing about builds the caller cannot read.
    #[test]
    fn only_visible_build_rows_count_against_the_cap() {
        let me = Uuid::new_v4();
        let other = Uuid::new_v4();
        let row = |name: &str, owner: Uuid| -> BuildChecksum {
            (
                name.into(),
                "1".into(),
                format!("{name}-sha"),
                Some(owner),
                false,
            )
        };
        let plain = BuildViewer {
            user_id: me,
            ..Default::default()
        };
        let mut visible = VisibleRows::new(&plain, 2);
        for i in 0..1_000 {
            visible.push(row(&format!("hidden{i}"), other)).unwrap();
        }
        visible.push(row("a", me)).unwrap();
        visible.push(row("b", me)).unwrap();
        assert_eq!(visible.rows.len(), 2, "hidden rows are dropped, not kept");
        let e = visible.push(row("c", me)).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(e.messages[0].contains("more than 2 build artifact rows"));
        let admin = BuildViewer {
            admin: true,
            ..Default::default()
        };
        let mut all = VisibleRows::new(&admin, 1);
        all.push(row("x", other)).unwrap();
        assert!(
            all.push(row("y", other)).is_err(),
            "an admin sees and counts all"
        );
    }

    /// R36: a load that hit its cap is refused, never answered partially.
    #[test]
    fn a_load_over_its_cap_is_refused_not_truncated() {
        assert_eq!(
            super::super::items::within_cap(vec![1, 2, 3], 3, "files").unwrap(),
            [1, 2, 3]
        );
        assert!(
            super::super::items::within_cap(Vec::<u8>::new(), 0, "files")
                .unwrap()
                .is_empty()
        );
        let e = super::super::items::within_cap(vec![1, 2, 3, 4], 3, "files").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(
            e.messages[0].contains("more than 3 files"),
            "{:?}",
            e.messages
        );
        assert!(!exceeds(REPO_CAP, REPO_CAP));
        assert!(exceeds(REPO_CAP + 1, REPO_CAP));
    }

    #[test]
    fn pushed_patterns_are_bound_not_spliced() {
        let f = all_like("name", 4);
        assert!(f.contains("unnest($4::text[])"), "{f}");
        assert!(f.ends_with("IS NOT FALSE"), "{f}");
    }

    #[test]
    fn body_wins_over_the_query_parameter() {
        let mut p = HashMap::new();
        p.insert("query".to_string(), "from-url".to_string());
        assert_eq!(query_text(b"from-body", &p).unwrap(), "from-body");
        assert_eq!(query_text(b"  \n", &p).unwrap(), "from-url");
        let e = query_text(b"", &HashMap::new()).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(query_text(&[0xff, 0xfe], &HashMap::new()).is_err());
    }

    #[test]
    fn a_json_body_is_unsupported() {
        let with = |ct: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::CONTENT_TYPE, ct.parse().unwrap());
            refuse_json_body(&h)
        };
        let e = with("application/json; charset=utf-8").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(with("text/plain").is_ok());
        assert!(refuse_json_body(&HeaderMap::new()).is_ok());
    }

    #[test]
    fn build_criteria_are_found_anywhere() {
        let c = |q: &str| parser::parse(q).unwrap().criteria;
        assert!(mentions_build(&c(
            r#"items.find({"$and":[{"artifact.module.build.name":"n"}]})"#
        )));
        assert!(!mentions_build(&c(r#"items.find({"$or":[{"name":"n"}]})"#)));
    }
}
