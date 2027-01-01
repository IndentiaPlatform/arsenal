//! Release bundle version reads (task 2.4, REQ-LIFECYCLE-001, 003, 023, 041):
//! `records/<n>`, `records/<n>/<v>` (and `latest`, `HEAD`), `statuses/<n>/<v>`,
//! `existence/<n>/<v>`, `names` and `groups`.
//!
//! A bundle of a project lives in `<project>-release-bundles-v2` and is only
//! addressable with `?project=`; without it every read looks in
//! `release-bundles-v2`.

use std::cmp::Ordering;

use axum::{
    extract::{Path, State},
    http::Uri,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

use super::create::iso;
use super::model::decode_segment;
use super::query::{self, FileRow, VersionRow};
use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::ArtifactoryError;
use crate::compat::lifecycle::repo::bundle_repo_key;
use crate::services::version_order::{
    compare_natural_segment, compare_semver_prerelease_identifier,
};

/// Default page size of the version list and the version details.
pub const DEFAULT_LIMIT: usize = 1000;
/// Default page size of `groups` (REQ-LIFECYCLE-044).
pub const GROUPS_DEFAULT_LIMIT: usize = 10;
/// The `project_key` shown for bundles outside projects.
pub const DEFAULT_PROJECT: &str = "default";
/// The version segment that names the newest version.
pub const LATEST: &str = "latest";

/// Query parameters of the read endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadQuery {
    pub project: Option<String>,
    pub limit: Option<usize>,
    pub offset: usize,
    pub order_by: Option<String>,
    pub order_asc: bool,
    pub tag: Option<String>,
}

impl ReadQuery {
    pub fn parse(query: Option<&str>) -> Self {
        let mut q = Self {
            project: None,
            limit: None,
            offset: 0,
            order_by: None,
            order_asc: false,
            tag: None,
        };
        for (k, v) in url::form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
            let non_empty = (!v.is_empty()).then(|| v.clone().into_owned());
            match k.as_ref() {
                "project" => q.project = non_empty,
                "limit" => q.limit = v.parse().ok(),
                "offset" => q.offset = v.parse().unwrap_or(0),
                "order_by" => q.order_by = non_empty,
                "order_asc" => q.order_asc = v.eq_ignore_ascii_case("true"),
                "tag" => q.tag = non_empty,
                _ => {}
            }
        }
        q
    }

    /// The bundle repository these reads look in.
    pub fn repo_key(&self) -> String {
        bundle_repo_key(self.project.as_deref())
    }

    pub(crate) fn limit_or(&self, default: usize) -> usize {
        self.limit.unwrap_or(default)
    }
}

/// SemVer precedence, made total: the numeric core segment by segment, a
/// pre-release below its release, pre-release identifiers per SemVer, and
/// the full strings as the last tie-break (build metadata, odd shapes).
pub fn semver_cmp(a: &str, b: &str) -> Ordering {
    fn split(v: &str) -> (&str, Option<&str>) {
        let v = v.split_once('+').map_or(v, |(core, _)| core);
        match v.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (v, None),
        }
    }
    let ((ca, pa), (cb, pb)) = (split(a), split(b));
    let mut core_a = ca.split('.');
    let mut core_b = cb.split('.');
    let core = loop {
        match (core_a.next(), core_b.next()) {
            (None, None) => break Ordering::Equal,
            (Some(_), None) => break Ordering::Greater,
            (None, Some(_)) => break Ordering::Less,
            (Some(x), Some(y)) => match compare_natural_segment(x, y) {
                Ordering::Equal => continue,
                o => break o,
            },
        }
    };
    let pre = match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => {
            let mut xs = x.split('.');
            let mut ys = y.split('.');
            loop {
                match (xs.next(), ys.next()) {
                    (None, None) => break Ordering::Equal,
                    (Some(_), None) => break Ordering::Greater,
                    (None, Some(_)) => break Ordering::Less,
                    (Some(p), Some(q)) => match compare_semver_prerelease_identifier(p, q) {
                        Ordering::Equal => continue,
                        o => break o,
                    },
                }
            }
        }
    };
    core.then(pre).then_with(|| a.cmp(b))
}

/// Order `rows` (newest first as loaded) per the query, keep the tag filter.
pub fn order_versions(mut rows: Vec<VersionRow>, q: &ReadQuery) -> Vec<VersionRow> {
    if let Some(tag) = &q.tag {
        rows.retain(|r| r.tag.as_deref() == Some(tag.as_str()));
    }
    let by_semver = q.order_by.as_deref() == Some("release_bundle_semver");
    rows.sort_by(|a, b| {
        let o = if by_semver {
            semver_cmp(&a.version, &b.version)
        } else {
            a.created_millis
                .cmp(&b.created_millis)
                .then_with(|| a.version.cmp(&b.version))
        };
        if q.order_asc {
            o
        } else {
            o.reverse()
        }
    });
    rows
}

fn page<T: Clone>(items: &[T], offset: usize, limit: usize) -> Vec<T> {
    items.iter().skip(offset).take(limit).cloned().collect()
}

fn project_key(row: &VersionRow) -> &str {
    row.project_key
        .as_deref()
        .filter(|p| !p.is_empty())
        .unwrap_or(DEFAULT_PROJECT)
}

/// One entry of the version list.
pub fn version_entry(row: &VersionRow) -> Value {
    let mut v = json!({
        "repository_key": row.repository_key,
        "project_key": project_key(row),
        "release_bundle_name": row.name,
        "release_bundle_version": row.version,
        "status": row.status,
        "release_status": row.release_status,
        "draft": row.draft,
        "created_by": row.created_by,
        "created": iso(row.created_millis),
        "created_millis": row.created_millis,
    });
    if let Some(tag) = &row.tag {
        v["tag"] = json!(tag);
    }
    if let Some(stage) = &row.current_stage {
        v["current_stage"] = json!(stage);
    }
    v
}

/// `GET records/<n>`: the page of versions.
pub fn versions_body(rows: &[VersionRow], q: &ReadQuery) -> Value {
    let limit = q.limit_or(DEFAULT_LIMIT);
    let list: Vec<Value> = page(rows, q.offset, limit)
        .iter()
        .map(version_entry)
        .collect();
    json!({
        "release_bundles": list,
        "total": rows.len(),
        "limit": limit,
        "offset": q.offset,
    })
}

fn file_entry(f: &FileRow) -> Value {
    json!({
        "path": f.source_path,
        "checksum": f.sha256,
        "sha256": f.sha256,
        "source_repository_key": f.source_repository_key,
        "package_type": f.package_type,
        "package_name": f.package_name,
        "package_version": f.package_version,
        "size": f.size,
    })
}

/// `GET records/<n>/<v>`: the version with its page of files.
pub fn details_body(row: &VersionRow, files: &[FileRow], q: &ReadQuery) -> Value {
    let limit = q.limit_or(DEFAULT_LIMIT);
    let mut v = version_entry(row);
    v["total_artifacts_count"] = json!(files.len());
    v["artifacts"] = page(files, q.offset, limit)
        .iter()
        .map(file_entry)
        .collect();
    v["limit"] = json!(limit);
    v["offset"] = json!(q.offset);
    v
}

/// Group `rows` (all live versions of one bundle repository) per name: the
/// name, its version count and its newest version, in name order.
pub fn groups(rows: &[VersionRow]) -> Vec<Value> {
    let mut names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let versions: Vec<&VersionRow> = rows.iter().filter(|r| r.name == name).collect();
            let latest = versions
                .iter()
                .max_by(|a, b| {
                    a.created_millis
                        .cmp(&b.created_millis)
                        .then_with(|| semver_cmp(&a.version, &b.version))
                })
                .expect("a grouped name has a version");
            json!({
                "release_bundle_name": name,
                "repository_key": latest.repository_key,
                "project_key": project_key(latest),
                "release_bundle_versions_count": versions.len(),
                "release_bundle_version_latest": latest.version,
                "last_version_created_millis": latest.created_millis,
            })
        })
        .collect()
}

/// `GET names`: each bundle name once.
pub fn names_body(rows: &[VersionRow]) -> Value {
    let list: Vec<Value> = groups(rows)
        .into_iter()
        .map(|g| {
            json!({
                "release_bundle_name": g["release_bundle_name"],
                "repository_key": g["repository_key"],
                "project_key": g["project_key"],
            })
        })
        .collect();
    json!({ "release_bundles": list })
}

/// `GET groups`: a page of [`groups`].
pub fn groups_body(rows: &[VersionRow], q: &ReadQuery) -> Value {
    let all = groups(rows);
    let limit = q.limit_or(GROUPS_DEFAULT_LIMIT);
    json!({
        "release_bundles": page(&all, q.offset, limit),
        "total": all.len(),
        "limit": limit,
        "offset": q.offset,
    })
}

fn not_found(repo_key: &str, name: &str, version: &str) -> Response {
    ArtifactoryError::not_found(format!(
        "Release bundle {name}/{version} not found in {repo_key}"
    ))
    .into_response()
}

fn fail(e: crate::error::AppError) -> Response {
    ArtifactoryError::from(e).into_response()
}

/// The version `<v>` of `<n>` (or the newest one for `latest`).
async fn resolve(
    state: &SharedState,
    repo_key: &str,
    name: &str,
    version: &str,
) -> crate::error::Result<Option<VersionRow>> {
    if version == LATEST {
        let rows = query::versions(&state.db, repo_key, name).await?;
        return Ok(rows.into_iter().next());
    }
    query::version(&state.db, repo_key, name, version).await
}

/// `GET records/<n>`.
pub async fn list(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    match query::versions(&state.db, &q.repo_key(), &name).await {
        Ok(rows) => Json(versions_body(&order_versions(rows, &q), &q)).into_response(),
        Err(e) => fail(e),
    }
}

/// `GET|HEAD records/<n>/<v>` and `records/<n>/latest`.
pub async fn details(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let (repo_key, version) = (q.repo_key(), decode_segment(&version));
    let row = match resolve(&state, &repo_key, &name, &version).await {
        Ok(Some(row)) => row,
        Ok(None) => return not_found(&repo_key, &name, &version),
        Err(e) => return fail(e),
    };
    match query::files(&state.db, row.id).await {
        Ok(files) => Json(details_body(&row, &files, &q)).into_response(),
        Err(e) => fail(e),
    }
}

/// `GET statuses/<n>/<v>`.
pub async fn status(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let (repo_key, version) = (q.repo_key(), decode_segment(&version));
    match resolve(&state, &repo_key, &name, &version).await {
        Ok(Some(row)) => Json(json!({ "status": row.status })).into_response(),
        Ok(None) => not_found(&repo_key, &name, &version),
        Err(e) => fail(e),
    }
}

/// `GET existence/<n>/<v>`: always `200`, `{"exists":bool}`.
pub async fn existence(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    Path((name, version)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    let version = decode_segment(&version);
    match resolve(&state, &q.repo_key(), &name, &version).await {
        Ok(found) => Json(json!({ "exists": found.is_some() })).into_response(),
        Err(e) => fail(e),
    }
}

/// `GET names`.
pub async fn names(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    match query::all_versions(&state.db, &q.repo_key()).await {
        Ok(rows) => Json(names_body(&rows)).into_response(),
        Err(e) => fail(e),
    }
}

/// `GET groups`.
pub async fn groups_page(
    State(state): State<SharedState>,
    CompatUser(_user): CompatUser,
    uri: Uri,
) -> Response {
    let q = ReadQuery::parse(uri.query());
    match query::all_versions(&state.db, &q.repo_key()).await {
        Ok(rows) => Json(groups_body(&rows, &q)).into_response(),
        Err(e) => fail(e),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn row(name: &str, version: &str, millis: i64, tag: Option<&str>) -> VersionRow {
        VersionRow {
            id: Uuid::nil(),
            repository_key: "release-bundles-v2".into(),
            project_key: None,
            name: name.into(),
            version: version.into(),
            status: "COMPLETED".into(),
            release_status: "PRE_RELEASE".into(),
            current_stage: None,
            draft: false,
            tag: tag.map(Into::into),
            created_by: "admin".into(),
            created_millis: millis,
        }
    }

    fn file(path: &str) -> FileRow {
        FileRow {
            source_repository_key: "src".into(),
            source_path: path.into(),
            sha256: "a".repeat(64),
            size: 3,
            package_type: "generic".into(),
            package_name: None,
            package_version: None,
        }
    }

    #[test]
    fn query_parses_paging_order_tag_and_project() {
        let q = ReadQuery::parse(Some(
            "limit=2&offset=1&order_by=release_bundle_semver&order_asc=TRUE&tag=t&project=p",
        ));
        assert_eq!(q.limit, Some(2));
        assert_eq!(q.offset, 1);
        assert_eq!(q.order_by.as_deref(), Some("release_bundle_semver"));
        assert!(q.order_asc);
        assert_eq!(q.tag.as_deref(), Some("t"));
        assert_eq!(q.repo_key(), "p-release-bundles-v2");
        let d = ReadQuery::parse(Some("limit=x&offset=-1&project="));
        assert_eq!((d.limit, d.offset), (None, 0));
        assert_eq!(d.repo_key(), "release-bundles-v2");
        assert_eq!(ReadQuery::parse(None).limit_or(7), 7);
    }

    #[test]
    fn semver_orders_numerically_and_prereleases_first() {
        let mut v = vec![
            "1.10.0",
            "1.2.0",
            "1.0.0",
            "1.2.0-rc.1",
            "1.2.0-alpha",
            "1.2.0-rc.10",
            "1.2.0-rc.2",
            "2",
            "1.2",
            "1.2.0+b",
        ];
        v.sort_by(|a, b| semver_cmp(a, b));
        assert_eq!(
            v,
            vec![
                "1.0.0",
                "1.2",
                "1.2.0-alpha",
                "1.2.0-rc.1",
                "1.2.0-rc.2",
                "1.2.0-rc.10",
                "1.2.0",
                "1.2.0+b",
                "1.10.0",
                "2",
            ]
        );
        assert_eq!(semver_cmp("1.2.0-rc", "1.2.0-rc.1"), Ordering::Less);
        assert_eq!(semver_cmp("1.2.0-rc.1", "1.2.0-rc"), Ordering::Greater);
    }

    #[test]
    fn versions_order_by_created_or_semver_and_filter_by_tag() {
        let rows = vec![
            row("n", "1.2.0", 3, None),
            row("n", "1.10.0", 2, Some("t")),
            row("n", "1.0.0", 1, None),
        ];
        let names = |rs: &[VersionRow]| rs.iter().map(|r| r.version.clone()).collect::<Vec<_>>();
        let q = ReadQuery::parse(Some("order_by=release_bundle_semver&order_asc=true"));
        assert_eq!(
            names(&order_versions(rows.clone(), &q)),
            ["1.0.0", "1.2.0", "1.10.0"]
        );
        let q = ReadQuery::parse(None);
        assert_eq!(
            names(&order_versions(rows.clone(), &q)),
            ["1.2.0", "1.10.0", "1.0.0"]
        );
        let q = ReadQuery::parse(Some("order_asc=true"));
        assert_eq!(
            names(&order_versions(rows.clone(), &q)),
            ["1.0.0", "1.10.0", "1.2.0"]
        );
        let q = ReadQuery::parse(Some("tag=t"));
        let tagged = order_versions(rows, &q);
        assert_eq!(names(&tagged), ["1.10.0"]);
        assert_eq!(versions_body(&tagged, &q)["release_bundles"][0]["tag"], "t");
    }

    #[test]
    fn version_list_pages_and_echoes_paging() {
        let rows: Vec<VersionRow> = (0..3).map(|i| row("n", &i.to_string(), i, None)).collect();
        let q = ReadQuery::parse(Some("limit=2&offset=1"));
        let body = versions_body(&rows, &q);
        assert_eq!(body["total"], 3);
        assert_eq!(body["limit"], 2);
        assert_eq!(body["offset"], 1);
        assert_eq!(body["release_bundles"].as_array().unwrap().len(), 2);
        let e = &body["release_bundles"][0];
        assert_eq!(e["release_bundle_version"], "1");
        assert_eq!(e["status"], "COMPLETED");
        assert_eq!(e["release_status"], "PRE_RELEASE");
        assert_eq!(e["draft"], false);
        assert_eq!(e["project_key"], DEFAULT_PROJECT);
        assert!(e.get("tag").is_none());
        assert_eq!(versions_body(&rows, &ReadQuery::parse(None))["limit"], 1000);
    }

    #[test]
    fn details_page_the_files_but_count_them_all() {
        let r = row("n", "1", 5, None);
        let files = vec![file("a/1.txt"), file("a/2.txt")];
        let body = details_body(&r, &files, &ReadQuery::parse(Some("limit=1&offset=1")));
        assert_eq!(body["total_artifacts_count"], 2);
        let arts = body["artifacts"].as_array().unwrap();
        assert_eq!(arts.len(), 1);
        assert_eq!(arts[0]["path"], "a/2.txt");
        assert_eq!(arts[0]["checksum"], "a".repeat(64));
        assert_eq!(arts[0]["source_repository_key"], "src");
        assert_eq!(arts[0]["package_type"], "generic");
        assert_eq!(arts[0]["size"], 3);
        assert_eq!(body["created_millis"], 5);
        assert_eq!(body["created_by"], "admin");
    }

    #[test]
    fn names_and_groups_list_each_name_once() {
        let mut p = row("b", "1", 1, None);
        p.project_key = Some("proj".into());
        let rows = vec![
            row("a", "1.10.0", 2, None),
            row("a", "1.2.0", 2, None),
            row("a", "1.0.0", 1, None),
            p,
        ];
        let names = names_body(&rows);
        assert_eq!(
            names,
            json!({"release_bundles": [
                {"release_bundle_name": "a", "repository_key": "release-bundles-v2", "project_key": "default"},
                {"release_bundle_name": "b", "repository_key": "release-bundles-v2", "project_key": "proj"},
            ]})
        );
        let g = groups_body(&rows, &ReadQuery::parse(None));
        assert_eq!(g["total"], 2);
        assert_eq!(g["limit"], GROUPS_DEFAULT_LIMIT);
        assert_eq!(g["offset"], 0);
        assert_eq!(g["release_bundles"][0]["release_bundle_versions_count"], 3);
        // equal creation times: the higher SemVer is the latest
        assert_eq!(
            g["release_bundles"][0]["release_bundle_version_latest"],
            "1.10.0"
        );
        let paged = groups_body(&rows, &ReadQuery::parse(Some("limit=1&offset=1")));
        assert_eq!(paged["release_bundles"][0]["release_bundle_name"], "b");
        assert_eq!(names_body(&[]), json!({"release_bundles": []}));
    }
}
