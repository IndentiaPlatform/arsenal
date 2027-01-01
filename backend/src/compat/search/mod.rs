//! The Artifactory REST searches (compat/PLAN-core.md task 4.2,
//! REQ-AF-SEARCH-020..034): `api/search/<kind>` and `api/versions`.
//!
//! Every search reads its candidates through the shared item loader
//! ([`super::items::load`]) with the caller's [`ReadScope`], so a search
//! returns only what the caller may read, include patterns of path-scoped
//! permission targets honoured (REQ-AF-SEARCH-033). This module holds the
//! request context, the `repos` scoping and the result rendering; the
//! searches themselves live in [`rest`], [`gavc`] and [`versions`].

pub mod gavc;
pub mod rest;
pub mod versions;

use std::collections::BTreeMap;

use axum::{
    http::{header, HeaderMap, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Router,
};
use serde_json::{json, Map, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;

use super::aql::eval;
use super::aql::parser::{Criteria, Field, Op, Subject};
use super::auth::CompatAuthState;
use super::error::ArtifactoryError;
use super::items::{full_path, ItemFilter, LoadedItem, ReadScope};

pub(crate) type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// `404` body of a search that found nothing where the original answers so.
pub const NO_RESULTS: &str = "No results found.";

/// The search routes, mounted by [`super::router`] behind the compat auth
/// (anonymous callers get `401`, REQ-AF-SEARCH-019).
pub fn routes(auth: CompatAuthState) -> Router<SharedState> {
    let s = |name: &str| format!("/artifactory/api/search/{name}");
    Router::new()
        .route(&s("artifact"), get(rest::artifact))
        .route(&s("prop"), get(rest::prop))
        .route(&s("checksum"), get(rest::checksum))
        .route(&s("pattern"), get(rest::pattern))
        .route(&s("creation"), get(rest::creation))
        .route(&s("dates"), get(rest::dates))
        .route(&s("usage"), get(rest::usage))
        .route(&s("badChecksum"), get(rest::bad_checksum))
        .route(&s("license"), get(rest::license))
        .route(&s("archive"), get(rest::archive))
        .route(&s("dependency"), get(rest::dependency))
        .route(&s("buildArtifacts"), post(super::build_artifacts::search))
        .route(
            "/artifactory/api/archive/buildArtifacts",
            post(super::build_artifacts::archive),
        )
        .route(&s("gavc"), get(gavc::gavc))
        .route(&s("versions"), get(gavc::versions))
        .route(&s("latestVersion"), get(gavc::latest_version))
        .route("/artifactory/api/versions/{*rest}", get(versions::latest))
        .layer(Extension(auth))
}

/// One search request: who asks, through which base URL.
pub struct Ctx<'a> {
    pub state: &'a SharedState,
    pub auth: &'a CompatAuthState,
    pub user: &'a AuthExtension,
    pub headers: &'a HeaderMap,
    /// `<scheme>://<host>/artifactory`.
    pub base: String,
}

impl<'a> Ctx<'a> {
    pub fn new(
        state: &'a SharedState,
        auth: &'a CompatAuthState,
        user: &'a AuthExtension,
        headers: &'a HeaderMap,
        uri: &Uri,
    ) -> Self {
        let base = format!(
            "{}/artifactory",
            crate::api::extractors::request_base_url_from_request(headers, Some(uri))
                .trim_end_matches('/')
        );
        Ctx {
            state,
            auth,
            user,
            headers,
            base,
        }
    }

    /// The caller's readable repositories, narrowed to `repos` when given
    /// (a virtual key reads its members, REQ-AF-SEARCH-017).
    pub async fn scope(&self, repos: &[String]) -> ApiResult<ReadScope> {
        let criteria = repos_criteria(repos);
        let criteria = super::aql::fields_ext::expand_virtuals(&self.state.db, criteria).await;
        super::aql::item_scope(self.state, self.auth, self.user, self.headers, &criteria).await
    }

    /// The readable items of `repos` (all readable repositories when empty)
    /// passing `filter`; files only unless `folders`.
    pub async fn items(
        &self,
        repos: &[String],
        filter: &ItemFilter,
        folders: bool,
    ) -> ApiResult<Vec<LoadedItem>> {
        let scope = self.scope(repos).await?;
        let mut items = super::items::load(&self.state.db, &scope, filter).await?;
        items.retain(|i| (folders || !i.item.folder) && i.item.name != ".");
        Ok(items)
    }

    pub fn storage_uri(&self, item: &eval::Item) -> String {
        super::storage::storage_uri(&self.base, &item.repo, &full_path(item))
    }
}

/// `repo` criteria for the `repos` parameter: an `$or` of the keys, or
/// nothing (every readable repository) when none is given.
pub fn repos_criteria(repos: &[String]) -> Criteria {
    if repos.is_empty() {
        return Criteria::And(Vec::new());
    }
    Criteria::Or(
        repos
            .iter()
            .map(|r| Criteria::Cmp(Subject::Field(Field::Repo), Op::Eq, r.clone()))
            .collect(),
    )
}

/// Values of a comma-separated parameter, trimmed, empty ones dropped.
pub fn list(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// The first value of `name` among the query pairs.
pub fn param<'p>(q: &'p [(String, String)], name: &str) -> Option<&'p str> {
    q.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// The `repos` parameter.
pub fn repos_param(q: &[(String, String)]) -> Vec<String> {
    list(param(q, "repos"))
}

/// What `X-Result-Detail` asks to add to each result (REQ-AF-SEARCH-021).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Detail {
    pub info: bool,
    pub properties: bool,
}

impl Detail {
    pub fn of(headers: &HeaderMap) -> Self {
        let mut d = Detail::default();
        for v in headers.get_all("x-result-detail") {
            for part in v.to_str().unwrap_or_default().split(',') {
                match part.trim().to_ascii_lowercase().as_str() {
                    "info" => d.info = true,
                    "properties" => d.properties = true,
                    _ => {}
                }
            }
        }
        d
    }
}

/// `key -> [values]` of an item's properties.
pub fn properties_map(props: &[(String, String)]) -> Value {
    let mut out: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (k, v) in props {
        out.entry(k.as_str()).or_default().push(v.as_str());
    }
    json!(out)
}

/// The file info fields `X-Result-Detail: info` adds.
pub fn info_fields(base: &str, li: &LoadedItem, out: &mut Map<String, Value>) {
    let item = &li.item;
    let path = full_path(item);
    let created = eval::iso(item.created);
    let modified = eval::iso(item.modified);
    let checksums = json!({
        "md5": item.md5,
        "sha1": item.sha1,
        "sha256": item.sha256,
    });
    let original = json!({
        "md5": li.original_md5.clone().or_else(|| item.md5.clone()),
        "sha1": li.original_sha1.clone().or_else(|| item.sha1.clone()),
        "sha256": item.sha256,
    });
    out.insert("repo".into(), json!(item.repo));
    out.insert("path".into(), json!(format!("/{path}")));
    out.insert("created".into(), json!(created));
    out.insert("createdBy".into(), json!(li.created_by));
    out.insert("lastModified".into(), json!(modified));
    out.insert("modifiedBy".into(), json!(li.modified_by));
    out.insert("lastUpdated".into(), json!(modified));
    if !item.folder {
        out.insert(
            "downloadUri".into(),
            json!(format!("{base}/{}/{}", item.repo, encode_path(&path))),
        );
        out.insert("size".into(), json!(item.size.to_string()));
        out.insert("checksums".into(), checksums);
        out.insert("originalChecksums".into(), original);
    }
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// One result row: `uri`, plus what `detail` asks for.
pub fn result_row(ctx: &Ctx<'_>, li: &LoadedItem, detail: Detail) -> Map<String, Value> {
    let mut row = Map::new();
    if detail.info {
        info_fields(&ctx.base, li, &mut row);
    }
    if detail.properties {
        row.insert("properties".into(), properties_map(&li.item.properties));
    }
    row.insert("uri".into(), json!(ctx.storage_uri(&li.item)));
    row
}

/// Items sorted by repository and path, for a stable answer.
pub fn sorted(mut items: Vec<LoadedItem>) -> Vec<LoadedItem> {
    items.sort_by(|a, b| {
        (a.item.repo.as_str(), full_path(&a.item)).cmp(&(b.item.repo.as_str(), full_path(&b.item)))
    });
    items
}

/// `{"results":[...]}` of the rows, as JSON.
pub fn results(rows: Vec<Map<String, Value>>) -> Response {
    json_response(json!({ "results": rows }))
}

pub fn json_response(body: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

/// A wildcard pattern (`*`, `?`) as a SQL `LIKE` operand.
pub fn like_of_wildcard(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    for ch in pattern.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            '*' => out.push('%'),
            '?' => out.push('_'),
            other => out.push(other),
        }
    }
    out
}

/// A time in milliseconds since the epoch.
pub fn millis(raw: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let ms: i64 = raw.trim().parse().ok()?;
    chrono::DateTime::from_timestamp_millis(ms)
}

/// A millisecond parameter: `None` when absent, `400` when malformed.
pub fn millis_param(
    q: &[(String, String)],
    name: &str,
) -> ApiResult<Option<chrono::DateTime<chrono::Utc>>> {
    match param(q, name).filter(|v| !v.trim().is_empty()) {
        None => Ok(None),
        Some(raw) => millis(raw).map(Some).ok_or_else(|| {
            ArtifactoryError::bad_request(format!("Invalid value for '{name}': {raw}"))
        }),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn detail_reads_both_flags() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-result-detail",
            HeaderValue::from_static("info, properties"),
        );
        assert_eq!(
            Detail::of(&h),
            Detail {
                info: true,
                properties: true
            }
        );
        h.insert("x-result-detail", HeaderValue::from_static("Properties"));
        assert_eq!(
            Detail::of(&h),
            Detail {
                info: false,
                properties: true
            }
        );
        assert_eq!(Detail::of(&HeaderMap::new()), Detail::default());
    }

    #[test]
    fn repos_param_becomes_an_or_of_keys() {
        assert_eq!(repos_criteria(&[]), Criteria::And(vec![]));
        let c = repos_criteria(&["a".into(), "b".into()]);
        assert_eq!(
            eval::named_repos(&c)
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert!(eval::named_repos(&repos_criteria(&[])).is_none());
        assert_eq!(list(Some(" a, ,b ")), vec!["a", "b"]);
    }

    #[test]
    fn properties_group_values_per_key() {
        let p = vec![
            ("color".to_string(), "red".to_string()),
            ("color".to_string(), "blue".to_string()),
            ("size".to_string(), "s".to_string()),
        ];
        assert_eq!(
            properties_map(&p),
            json!({"color": ["red", "blue"], "size": ["s"]})
        );
    }

    #[test]
    fn wildcards_map_to_like() {
        assert_eq!(like_of_wildcard("*.ja?"), "%.ja_");
        assert_eq!(like_of_wildcard("a_b%"), "a\\_b\\%");
    }

    #[test]
    fn millis_parse_or_refuse() {
        let q = vec![("from".to_string(), "1000".to_string())];
        assert_eq!(
            millis_param(&q, "from")
                .unwrap()
                .unwrap()
                .timestamp_millis(),
            1000
        );
        assert!(millis_param(&q, "to").unwrap().is_none());
        let bad = vec![("from".to_string(), "x".to_string())];
        assert!(millis_param(&bad, "from").is_err());
    }
}
