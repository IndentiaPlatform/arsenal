//! The search API over the native artifacts (N3.2): `GET /v1/search`,
//! `/v1/search/assets`, `/v1/search/assets/download`,
//! `/v1/search/repositories`, `/v1/search/versions`, `/v1/search/suggest`
//! (REQ-NEXUS-CONTENT-012..017, 090..093; FMT-B-045).
//!
//! There is no search index: the candidates are the live assets of every
//! hosted or proxy repository the caller may browse or read (narrowed by
//! `repository`/`format` first), grouped into components exactly as
//! `/v1/components` groups them, then filtered. Filters split in two:
//! component filters (name, group, version, keyword, coordinates) select a
//! component; asset filters (checksums, `maven.extension`/`classifier`,
//! `lastBlobUpdated`) select its assets, and a component without a matching
//! asset is no hit.

use std::cmp::Ordering;

use axum::{
    extract::{RawQuery, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::nexus::auth::{NexusCaller, NexusPrincipal};
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::base_url::NexusBaseUrl;
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::ids;
use crate::compat::nexus::repos::cleanup_select::compare_versions;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers::{self, Resolved};

use super::assets::{self, AssetRow, RepoFacts};
use super::components::{self, Coordinate, Grouped};
use super::search_params::{
    attribute_format, pairs, Direction, Pattern, RepositoriesParams, SearchParams, SortField,
    SuggestParams, VersionSort, VersionsParams,
};

/// Items per page of `/v1/search` and `/v1/search/assets`.
pub const PAGE: usize = 50;

/// A repository in scope with its live assets.
pub struct Scope {
    r: Resolved,
    facts: RepoFacts,
    rows: Vec<AssetRow>,
}

/// One matching component; `comp.assets` holds the matching assets only.
#[derive(Debug, Clone)]
pub struct Hit {
    pub repo: usize,
    pub comp: Grouped,
    pub updated: DateTime<Utc>,
}

fn ms(t: &DateTime<Utc>) -> i64 {
    t.timestamp_millis()
}

/// The repositories in scope: visible, hosted or proxy (groups hold no
/// content of their own), of `repository` and `format` when given.
async fn scope(
    state: &SharedState,
    principal: &NexusPrincipal,
    authz: &Authz,
    repository: Option<&str>,
    format: Option<&str>,
) -> Result<Vec<Scope>, Response> {
    let repos = handlers::content_visible(state, principal, authz)
        .await
        .map_err(IntoResponse::into_response)?;
    let mut out = Vec::new();
    for r in repos {
        if r.kind == NexusType::Group
            || repository.is_some_and(|n| n != r.repo.key)
            || format.is_some_and(|f| f != r.format)
        {
            continue;
        }
        let rows = assets::nexus_rows(state, &r)
            .await
            .map_err(assets::db_err)?;
        let facts = RepoFacts::of(&r);
        out.push(Scope { r, facts, rows });
    }
    Ok(out)
}

/// Whether a component of `format` at `version` is a prerelease (maven2,
/// raw and docker never are).
pub fn is_prerelease(format: &str, version: &str) -> bool {
    if matches!(format, "maven2" | "raw" | "docker") {
        return false;
    }
    let v = version.to_ascii_lowercase();
    v.contains('-')
        || ["alpha", "beta", "rc", "dev", "pre"]
            .iter()
            .any(|m| v.contains(m))
}

fn opt_matches(p: &Option<Pattern>, s: &str) -> bool {
    p.as_ref().is_none_or(|p| p.matches(s))
}

/// Whether the `<prefix>.<attr>` filter is about the asset, not the
/// component.
fn asset_attribute(key: &str) -> bool {
    matches!(key, "maven.extension" | "maven.classifier") || pypi_form_attribute(key).is_some()
}

/// The upload-form field a `pypi.<field>` parameter searches (anything but
/// the component's own `name`/`version`).
fn pypi_form_attribute(key: &str) -> Option<&str> {
    key.strip_prefix("pypi.")
        .filter(|f| !f.is_empty() && !matches!(*f, "name" | "version"))
}

/// The component filters of `p` on a component of `format`.
pub fn component_matches(p: &SearchParams, format: &str, c: &Coordinate, updated: i64) -> bool {
    let group = c.group.as_deref().unwrap_or("");
    if !(opt_matches(&p.group, group)
        && opt_matches(&p.name, &c.name)
        && opt_matches(&p.version, &c.version))
    {
        return false;
    }
    if let Some(q) = &p.q {
        let hay = [&c.name, group, &c.version].map(|s| s.to_lowercase());
        let all = q.split_whitespace().all(|t| {
            let t = t.trim_matches('*').to_lowercase();
            hay.iter().any(|h| h.contains(&t))
        });
        if !all {
            return false;
        }
    }
    if let Some(pre) = p.prerelease {
        if is_prerelease(format, &c.version) != pre {
            return false;
        }
    }
    if let Some(t) = &p.last_updated {
        if ms(t) != updated {
            return false;
        }
    }
    for (key, pat) in &p.attributes {
        let (prefix, attr) = key.split_once('.').unwrap_or((key, ""));
        if attribute_format(prefix) != format {
            return false;
        }
        if asset_attribute(key) {
            continue;
        }
        let ok = match (prefix, attr) {
            ("maven", "groupId") => pat.matches(group),
            ("maven", "artifactId") => pat.matches(&c.name),
            ("maven", "baseVersion" | "version") => pat.matches(&c.version),
            ("raw", "name") => pat.matches(&c.name) || pat.matches(c.name.trim_start_matches('/')),
            ("npm", "scope") => c
                .name
                .strip_prefix('@')
                .and_then(|n| n.split_once('/'))
                .is_some_and(|(s, _)| pat.matches(s)),
            (_, "imageName" | "id" | "name") => pat.matches(&c.name),
            (_, "imageTag" | "version") => pat.matches(&c.version),
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Whether `p` filters assets at all.
pub fn has_asset_filters(p: &SearchParams) -> bool {
    p.md5.is_some()
        || p.sha1.is_some()
        || p.sha256.is_some()
        || p.sha512.is_some()
        || p.last_blob_updated.is_some()
        || p.attributes.iter().any(|(k, _)| asset_attribute(k))
}

fn digest_is(want: &Option<String>, have: &Option<String>) -> bool {
    match want {
        None => true,
        Some(w) => have
            .as_deref()
            .is_some_and(|h| h.trim().eq_ignore_ascii_case(w)),
    }
}

/// The asset filters of `p` on an asset of `format`.
pub fn asset_matches(p: &SearchParams, format: &str, row: &AssetRow) -> bool {
    if !(digest_is(&p.md5, &row.checksum_md5)
        && digest_is(&p.sha1, &row.checksum_sha1)
        && digest_is(&p.sha512, &row.checksum_sha512)
        && digest_is(&p.sha256, &Some(row.checksum_sha256.clone())))
    {
        return false;
    }
    if let Some(t) = &p.last_blob_updated {
        if ms(t) != ms(&row.updated_at) {
            return false;
        }
    }
    let maven = || components::maven_coordinates(&row.nexus_path());
    for (key, pat) in &p.attributes {
        let ok = match key.as_str() {
            "maven.extension" if format == "maven2" => {
                maven().is_some_and(|m| pat.matches(&m.extension))
            }
            "maven.classifier" if format == "maven2" => {
                maven().is_some_and(|m| pat.matches(m.classifier.as_deref().unwrap_or("")))
            }
            k if format == "pypi" && pypi_form_attribute(k).is_some() => {
                let field = pypi_form_attribute(k).unwrap_or_default();
                row.search_attributes
                    .as_ref()
                    .and_then(|a| a.get(field))
                    .and_then(Value::as_str)
                    .is_some_and(|v| super::pypi_hosted::form_value_matches(v, |w| pat.matches(w)))
            }
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// The components of `scopes` matching `p`, in result order.
pub fn hits(p: &SearchParams, scopes: &[(String, String, &[AssetRow])]) -> Vec<Hit> {
    let asset_filtered = has_asset_filters(p);
    let mut out = Vec::new();
    for (k, (_, format, rows)) in scopes.iter().enumerate() {
        for mut comp in components::group(format, rows) {
            let updated = comp
                .assets
                .iter()
                .map(|&i| rows[i].updated_at)
                .max()
                .unwrap_or_default();
            if !component_matches(p, format, &comp.coordinate, ms(&updated)) {
                continue;
            }
            if asset_filtered {
                comp.assets.retain(|&i| asset_matches(p, format, &rows[i]));
                if comp.assets.is_empty() {
                    continue;
                }
            }
            out.push(Hit {
                repo: k,
                comp,
                updated,
            });
        }
    }
    if let Some(sort) = p.sort {
        let key_cmp = |a: &Hit, b: &Hit| -> Ordering {
            let (ca, cb) = (&a.comp.coordinate, &b.comp.coordinate);
            match sort {
                SortField::Group => ca.group.cmp(&cb.group),
                SortField::Name => ca.name.cmp(&cb.name),
                SortField::Version => compare_versions(&ca.version, &cb.version),
                SortField::Repository => scopes[a.repo].0.cmp(&scopes[b.repo].0),
            }
        };
        out.sort_by(|a, b| match p.effective_direction() {
            Direction::Asc => key_cmp(a, b),
            Direction::Desc => key_cmp(b, a),
        });
    }
    out
}

/// Parses, loads and matches a `/v1/search*` query.
async fn run(
    state: &SharedState,
    principal: &NexusPrincipal,
    authz: &Authz,
    raw: Option<String>,
) -> Result<(SearchParams, Vec<Scope>, Vec<Hit>), Response> {
    let p = SearchParams::parse(&pairs(raw.as_deref())).map_err(IntoResponse::into_response)?;
    let format = p.implied_format();
    let mut scopes = scope(
        state,
        principal,
        authz,
        p.repository.as_deref(),
        format.as_deref(),
    )
    .await?;
    // the digests the native rows lack are only hashed when filtered on
    if p.md5.is_some() || p.sha1.is_some() || p.sha512.is_some() {
        for s in &mut scopes {
            assets::complete(state, &s.r, &mut s.rows).await;
        }
    }
    let views: Vec<(String, String, &[AssetRow])> = scopes
        .iter()
        .map(|s| (s.r.repo.key.clone(), s.r.format.clone(), s.rows.as_slice()))
        .collect();
    let found = hits(&p, &views);
    Ok((p, scopes, found))
}

/// Hashes the missing digests of the assets about to be rendered.
async fn complete(state: &SharedState, scopes: &mut [Scope], shown: &[(usize, usize)]) {
    for &(k, i) in shown {
        let s = &mut scopes[k];
        assets::complete(state, &s.r, std::slice::from_mut(&mut s.rows[i])).await;
    }
}

/// `GET /v1/search` (REQ-NEXUS-CONTENT-012, 090).
pub async fn search(
    State(state): State<SharedState>,
    NexusCaller(principal): NexusCaller,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    RawQuery(raw): RawQuery,
) -> Response {
    let (p, mut scopes, found) = match run(&state, &principal, &authz, raw).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let offset = match assets::offset_of(p.continuation_token.as_deref()) {
        Ok(o) => o,
        Err(e) => return e.into_response(),
    };
    let total = found.len();
    let slice: Vec<Hit> = found.into_iter().skip(offset).take(PAGE).collect();
    complete(&state, &mut scopes, &flatten(&slice)).await;
    let items = slice
        .iter()
        .map(|h| {
            let s = &scopes[h.repo];
            components::render(&base, &s.facts, &s.rows, &h.comp)
        })
        .collect();
    Json(assets::page(items, offset, total)).into_response()
}

/// The matching assets of `found`, in result order.
fn flatten(found: &[Hit]) -> Vec<(usize, usize)> {
    found
        .iter()
        .flat_map(|h| h.comp.assets.iter().map(move |&i| (h.repo, i)))
        .collect()
}

/// `GET /v1/search/assets` (REQ-NEXUS-CONTENT-013, 090).
pub async fn search_assets(
    State(state): State<SharedState>,
    NexusCaller(principal): NexusCaller,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    RawQuery(raw): RawQuery,
) -> Response {
    let (p, mut scopes, found) = match run(&state, &principal, &authz, raw).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let offset = match assets::offset_of(p.continuation_token.as_deref()) {
        Ok(o) => o,
        Err(e) => return e.into_response(),
    };
    let all = flatten(&found);
    let total = all.len();
    let shown: Vec<(usize, usize)> = all.into_iter().skip(offset).take(PAGE).collect();
    complete(&state, &mut scopes, &shown).await;
    let items = shown
        .iter()
        .map(|&(k, i)| assets::render(&base, &scopes[k].facts, &scopes[k].rows[i]))
        .collect();
    Json(assets::page(items, offset, total)).into_response()
}

pub const NO_RESULTS: &str = "Asset search returned no results";
pub const MULTIPLE: &str = "Search returned multiple assets, please refine search criteria to find a single asset or use the sort query parameter to retrieve the first result.";

/// `GET /v1/search/assets/download` → `302` to the single (or, with
/// `sort`, the first) matching asset (REQ-NEXUS-CONTENT-014, 093).
pub async fn download(
    State(state): State<SharedState>,
    NexusCaller(principal): NexusCaller,
    Extension(authz): Extension<Authz>,
    base: NexusBaseUrl,
    RawQuery(raw): RawQuery,
) -> Response {
    let (p, scopes, found) = match run(&state, &principal, &authz, raw).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let all = flatten(&found);
    let pick = match (all.len(), p.sort) {
        (0, _) => return NexusError::xo_text(StatusCode::NOT_FOUND, NO_RESULTS).into_response(),
        (1, _) | (_, Some(_)) => all[0],
        _ => return NexusError::xo_text(StatusCode::BAD_REQUEST, MULTIPLE).into_response(),
    };
    let s = &scopes[pick.0];
    let url = base.asset(&s.facts.name, &s.rows[pick.1].nexus_path());
    (StatusCode::FOUND, [(header::LOCATION, url)]).into_response()
}

/// `POST /v1/search/assets/download` and the other unsupported methods of
/// the search resources → Siesta `405` (FMT-B-045).
pub async fn method_not_allowed() -> Response {
    NexusError::siesta(StatusCode::METHOD_NOT_ALLOWED).into_response()
}

/// The `(scope, component)` pairs of the named component (`group` only
/// checked when given), over every visible repository of `format`.
async fn named(
    state: &SharedState,
    principal: &NexusPrincipal,
    authz: &Authz,
    format: &str,
) -> Result<Vec<(Scope, Vec<Grouped>)>, Response> {
    let scopes = scope(state, principal, authz, None, Some(format)).await?;
    Ok(scopes
        .into_iter()
        .map(|s| {
            let comps = components::group(&s.r.format, &s.rows);
            (s, comps)
        })
        .collect())
}

fn same(want: Option<&str>, have: Option<&str>) -> bool {
    want.is_none_or(|w| have == Some(w))
}

/// `GET /v1/search/repositories?format&[namespace]&name&version`
/// (REQ-NEXUS-CONTENT-015).
pub async fn repositories(
    State(state): State<SharedState>,
    NexusCaller(principal): NexusCaller,
    Extension(authz): Extension<Authz>,
    RawQuery(raw): RawQuery,
) -> Response {
    let p = match RepositoriesParams::parse(&pairs(raw.as_deref())) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let found = match named(&state, &principal, &authz, &p.format).await {
        Ok(f) => f,
        Err(resp) => return resp,
    };
    let mut items = Vec::new();
    for (s, comps) in &found {
        let of_name: Vec<&Grouped> = comps
            .iter()
            .filter(|c| {
                c.coordinate.name == p.name
                    && same(p.namespace.as_deref(), c.coordinate.group.as_deref())
            })
            .collect();
        if !of_name.iter().any(|c| c.coordinate.version == p.version) {
            continue;
        }
        let versions: std::collections::BTreeSet<&str> = of_name
            .iter()
            .map(|c| c.coordinate.version.as_str())
            .collect();
        items.push(json!({
            "repositoryName": s.r.repo.key,
            "type": s.r.kind.as_str(),
            "versionCount": versions.len(),
        }));
    }
    let total = items.len();
    Json(json!({ "items": items, "totalCount": total })).into_response()
}

/// One version of `/v1/search/versions`.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionEntry {
    pub version: String,
    pub updated: DateTime<Utc>,
    pub repositories: Vec<String>,
}

/// Orders the version entries as `/v1/search/versions` lists them.
pub fn order_versions(entries: &mut [VersionEntry], sort: VersionSort, direction: Direction) {
    entries.sort_by(|a, b| {
        let o = match sort {
            VersionSort::Version => compare_versions(&a.version, &b.version),
            VersionSort::LastUpdated => a.updated.cmp(&b.updated),
            VersionSort::Repositories => a.repositories.cmp(&b.repositories),
        };
        match direction {
            Direction::Asc => o,
            Direction::Desc => o.reverse(),
        }
    });
}

/// `GET /v1/search/versions?format&group&name[&version&page&size&sort&direction]`
/// (REQ-NEXUS-CONTENT-016, 091).
pub async fn versions(
    State(state): State<SharedState>,
    NexusCaller(principal): NexusCaller,
    Extension(authz): Extension<Authz>,
    RawQuery(raw): RawQuery,
) -> Response {
    let p = match VersionsParams::parse(&pairs(raw.as_deref())) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let found = match named(&state, &principal, &authz, &p.format).await {
        Ok(f) => f,
        Err(resp) => return resp,
    };
    let mut by_version: std::collections::BTreeMap<String, VersionEntry> = Default::default();
    for (s, comps) in &found {
        for c in comps {
            let co = &c.coordinate;
            if !(same(p.name.as_deref(), Some(&co.name))
                && same(p.group.as_deref(), co.group.as_deref())
                && same(p.version.as_deref(), Some(&co.version)))
            {
                continue;
            }
            let updated = c
                .assets
                .iter()
                .map(|&i| s.rows[i].updated_at)
                .max()
                .unwrap_or_default();
            let e = by_version
                .entry(co.version.clone())
                .or_insert_with(|| VersionEntry {
                    version: co.version.clone(),
                    updated,
                    repositories: Vec::new(),
                });
            e.updated = e.updated.max(updated);
            if !e.repositories.contains(&s.r.repo.key) {
                e.repositories.push(s.r.repo.key.clone());
                e.repositories.sort();
            }
        }
    }
    let mut entries: Vec<VersionEntry> = by_version.into_values().collect();
    order_versions(&mut entries, p.sort, p.direction);
    let total = entries.len();
    let items: Vec<Value> = entries
        .iter()
        .skip(p.page.saturating_mul(p.size))
        .take(p.size)
        .map(|e| {
            json!({
                "version": e.version,
                "lastUpdated": assets::timestamp(&e.updated),
                "repositories": e.repositories,
            })
        })
        .collect();
    Json(json!({ "items": items, "total": total, "page": p.page, "size": p.size })).into_response()
}

/// Whether a suggestion query `q` (lower case) hits a component.
pub fn suggests(q: &str, c: &Coordinate) -> bool {
    c.name.to_lowercase().contains(q)
        || c.group
            .as_deref()
            .is_some_and(|g| g.to_lowercase().contains(q))
}

/// `GET /v1/search/suggest?q[&format&limit]` (REQ-NEXUS-CONTENT-017, 092).
pub async fn suggest(
    State(state): State<SharedState>,
    NexusCaller(principal): NexusCaller,
    Extension(authz): Extension<Authz>,
    RawQuery(raw): RawQuery,
) -> Response {
    let p = match SuggestParams::parse(&pairs(raw.as_deref())) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let Some(q) = p.q else {
        return Json(json!([])).into_response();
    };
    let scopes = match scope(&state, &principal, &authz, None, p.format.as_deref()).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let mut out = Vec::new();
    'all: for s in &scopes {
        for c in components::group(&s.r.format, &s.rows) {
            if p.limit.is_some_and(|l| out.len() >= l) {
                break 'all;
            }
            if !suggests(&q, &c.coordinate) {
                continue;
            }
            out.push(json!({
                "id": ids::encode(&s.r.repo.key, c.id),
                "name": c.coordinate.name,
                "group": c.coordinate.group,
                "version": c.coordinate.version,
                "format": s.r.format,
                "repository": s.r.repo.key,
            }));
        }
    }
    Json(Value::Array(out)).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::nexus::content::assets::tests::row;
    use crate::compat::nexus::content::search_params::pairs;

    fn params(q: &str) -> SearchParams {
        SearchParams::parse(&pairs(Some(q))).unwrap()
    }

    fn maven_rows() -> Vec<AssetRow> {
        [
            "io/ep/lib/1.0/lib-1.0.jar",
            "io/ep/lib/1.0/lib-1.0.pom",
            "io/ep/lib/1.1/lib-1.1.jar",
            "io/ep/lib/1.1/lib-1.1.pom",
            "io/ep/lib/1.1/lib-1.1-sources.jar",
        ]
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut r = row(p);
            r.id = uuid::Uuid::from_u128(i as u128 + 1);
            r.checksum_sha256 = format!("{i:064}");
            r
        })
        .collect()
    }

    fn raw_rows() -> Vec<AssetRow> {
        ["dir/one.txt", "dir/two.txt", "other/three.txt"]
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut r = row(p);
                r.id = uuid::Uuid::from_u128(i as u128 + 10);
                r.checksum_sha256 = format!("{:064}", i + 10);
                r
            })
            .collect()
    }

    fn run(q: &str) -> Vec<Hit> {
        let (m, r) = (maven_rows(), raw_rows());
        let scopes = vec![
            ("mvn".to_string(), "maven2".to_string(), m.as_slice()),
            ("raw".to_string(), "raw".to_string(), r.as_slice()),
        ];
        hits(&params(q), &scopes)
    }

    fn versions(h: &[Hit]) -> Vec<String> {
        h.iter()
            .map(|h| h.comp.coordinate.version.clone())
            .collect()
    }

    #[test]
    fn coordinates_keyword_and_versions_select_components() {
        assert_eq!(run("").len(), 5);
        assert_eq!(
            versions(&run("maven.groupId=io.ep&maven.artifactId=lib")),
            ["1.0", "1.1"]
        );
        assert_eq!(run("q=lib").len(), 2);
        assert_eq!(run("q=zznothing").len(), 0);
        assert_eq!(versions(&run("group=io.ep&name=lib&version=1.1")), ["1.1"]);
        assert_eq!(run("name=/dir/one.txt").len(), 1);
        assert_eq!(run("raw.name=dir/one.txt").len(), 1);
        // a format attribute restricts the format
        assert_eq!(run("raw.name=*one*").len(), 1);
    }

    #[test]
    fn asset_filters_keep_only_matching_assets() {
        let h = run("maven.groupId=io.ep&maven.extension=pom");
        assert_eq!(h.len(), 2);
        assert!(h.iter().all(|h| h.comp.assets.len() == 1));
        let h = run(&format!("sha256={:064}", 11));
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].comp.coordinate.name, "/dir/two.txt");
        let h = run("maven.classifier=sources");
        assert_eq!(versions(&h), ["1.1"]);
    }

    #[test]
    fn version_sort_defaults_to_newest_first() {
        let h = run("maven.artifactId=lib&sort=version");
        assert_eq!(versions(&h), ["1.1", "1.0"]);
        let h = run("maven.artifactId=lib&sort=version&direction=asc");
        assert_eq!(versions(&h), ["1.0", "1.1"]);
    }

    #[test]
    fn prerelease_never_holds_for_maven() {
        assert_eq!(run("format=maven2&prerelease=true").len(), 0);
        assert_eq!(run("prerelease=false").len(), 5);
        assert!(is_prerelease("npm", "1.0.0-beta.1"));
        assert!(!is_prerelease("maven2", "2.0-beta1"));
    }

    #[test]
    fn last_updated_is_an_exact_instant() {
        assert_eq!(run("last_updated=2026-11-23T10:11:12.345Z").len(), 5);
        assert_eq!(run("last_updated=2026-11-23T10:11:12.346Z").len(), 0);
        assert_eq!(run("lastBlobUpdated=2026-11-23T10:11:12.345Z").len(), 5);
        assert_eq!(run("lastBlobUpdated=2020-01-01T00:00:00Z").len(), 0);
    }

    #[test]
    fn versions_order_and_suggestions() {
        let at = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        let mut v = vec![
            VersionEntry {
                version: "1.9".into(),
                updated: at("2026-01-02T00:00:00Z"),
                repositories: vec!["b".into()],
            },
            VersionEntry {
                version: "1.10".into(),
                updated: at("2026-01-01T00:00:00Z"),
                repositories: vec!["a".into()],
            },
        ];
        order_versions(&mut v, VersionSort::Version, Direction::Desc);
        assert_eq!(v[0].version, "1.10");
        order_versions(&mut v, VersionSort::LastUpdated, Direction::Desc);
        assert_eq!(v[0].version, "1.9");
        order_versions(&mut v, VersionSort::Repositories, Direction::Asc);
        assert_eq!(v[0].version, "1.10");
        let c = Coordinate {
            group: Some("io.Ep".into()),
            name: "MyLib".into(),
            version: "1".into(),
        };
        assert!(suggests("ylib", &c));
        assert!(suggests("o.ep", &c));
        assert!(!suggests("zz", &c));
    }
}
