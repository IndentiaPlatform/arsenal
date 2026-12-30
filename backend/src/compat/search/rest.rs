//! Name, property, checksum, pattern, date, usage, checksum-health,
//! license, dependency and build-artifact searches (REQ-AF-SEARCH-020..024,
//! 027..033).

use axum::{
    extract::{Query, State},
    http::{HeaderMap, Uri},
    response::Response,
    Extension,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};

use crate::api::SharedState;

use super::super::access_tokens::presented_secret;
use super::super::aql::{eval, parser::wildcard};
use super::super::auth::{CompatAuthState, CompatUser};
use super::super::error::ArtifactoryError;
use super::super::items::{full_path, ItemFilter, LoadedItem};
use super::{
    json_response, like_of_wildcard, millis_param, param, repos_param, result_row, results, sorted,
    ApiResult, Ctx, Detail, NO_RESULTS,
};

type Params = Query<Vec<(String, String)>>;

/// Parameters every search reads besides its own criteria.
const RESERVED: [&str; 1] = ["repos"];

// ------------------------------------------------------------ pure parts ---

/// REQ-AF-SEARCH-020: the quick-search term, refused when empty or made of
/// wildcards only.
pub fn quick_term(name: Option<&str>) -> ApiResult<String> {
    let term = name.unwrap_or_default().trim();
    if term.is_empty() {
        return Err(ArtifactoryError::bad_request(
            "The search term cannot be empty",
        ));
    }
    if term.chars().all(|c| matches!(c, '*' | '?')) {
        return Err(ArtifactoryError::bad_request(
            "Search term containing only wildcards is not permitted",
        ));
    }
    Ok(term.to_string())
}

/// REQ-AF-SEARCH-022: the `key -> [accepted values]` criteria of a
/// property search (values comma-separated, `*` and `?` wildcards).
pub fn prop_criteria(q: &[(String, String)]) -> ApiResult<Vec<(String, Vec<String>)>> {
    let crit: Vec<(String, Vec<String>)> = q
        .iter()
        .filter(|(k, _)| !RESERVED.contains(&k.as_str()) && !k.is_empty())
        .map(|(k, v)| (k.clone(), super::list(Some(v))))
        .collect();
    if crit.is_empty() {
        return Err(ArtifactoryError::bad_request(
            "Properties search requires at least one property",
        ));
    }
    Ok(crit)
}

/// Whether `props` satisfy every key of `crit` (AND), each with any of its
/// values (an empty value list accepts any value).
pub fn props_match(props: &[(String, String)], crit: &[(String, Vec<String>)]) -> bool {
    crit.iter().all(|(key, wanted)| {
        props
            .iter()
            .any(|(k, v)| k == key && (wanted.is_empty() || wanted.iter().any(|w| wildcard(w, v))))
    })
}

/// REQ-AF-SEARCH-024: `repo:path-pattern`, `**` refused.
pub fn parse_pattern(raw: Option<&str>) -> ApiResult<(String, Vec<String>)> {
    let raw = raw.unwrap_or_default().trim();
    let Some((repo, path)) = raw.split_once(':').filter(|(r, _)| !r.is_empty()) else {
        return Err(ArtifactoryError::bad_request(
            "Pattern must be of the form <repo-key>:<path-pattern>",
        ));
    };
    if path.contains("**") {
        return Err(ArtifactoryError::bad_request(
            "Pattern search does not support '**' path patterns",
        ));
    }
    let segments = path
        .trim_matches('/')
        .split('/')
        .map(str::to_string)
        .collect();
    Ok((repo.to_string(), segments))
}

/// Whether the repository-relative `path` matches the pattern segments
/// (`*` and `?` within one segment).
pub fn pattern_matches(segments: &[String], path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts.len() == segments.len()
        && segments
            .iter()
            .zip(parts)
            .all(|(pattern, part)| wildcard(pattern, part))
}

/// A checksum parameter: hex only (no wildcard expansion, REQ-AF-SEARCH-023).
fn checksum_value(q: &[(String, String)], name: &str) -> ApiResult<Option<String>> {
    match param(q, name).map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) if v.chars().all(|c| c.is_ascii_hexdigit()) => Ok(Some(v.to_ascii_lowercase())),
        Some(v) => Err(ArtifactoryError::bad_request(format!(
            "Invalid {name} checksum: {v}"
        ))),
    }
}

/// REQ-AF-SEARCH-032: a 40-character hexadecimal SHA-1.
pub fn valid_sha1(raw: Option<&str>) -> ApiResult<String> {
    let v = raw.unwrap_or_default().trim();
    if v.len() == 40 && v.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(v.to_ascii_lowercase())
    } else {
        Err(ArtifactoryError::bad_request(format!(
            "'{v}' is not a valid SHA-1 checksum"
        )))
    }
}

/// The date fields a dates search may report (REQ-AF-SEARCH-028).
const DATE_FIELDS: [&str; 4] = [
    "created",
    "lastModified",
    "lastDownloaded",
    "lastRemoteDownloaded",
];

pub fn date_fields(raw: Option<&str>) -> ApiResult<Vec<String>> {
    let fields = super::list(raw);
    if fields.is_empty() {
        return Err(ArtifactoryError::bad_request(
            "The 'dateFields' parameter is mandatory",
        ));
    }
    if let Some(bad) = fields.iter().find(|f| !DATE_FIELDS.contains(&f.as_str())) {
        return Err(ArtifactoryError::bad_request(format!(
            "Unsupported date field: {bad}"
        )));
    }
    Ok(fields)
}

fn in_range(
    t: Option<DateTime<Utc>>,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> bool {
    t.is_some_and(|t| from.is_none_or(|f| t >= f) && to.is_none_or(|e| t <= e))
}

/// REQ-AF-SEARCH-029: not downloaded since `since` (and, never downloaded,
/// created before it); `created_before` narrows further.
pub fn unused_since(
    created: DateTime<Utc>,
    last_downloaded: Option<DateTime<Utc>>,
    since: DateTime<Utc>,
    created_before: Option<DateTime<Utc>>,
) -> bool {
    last_downloaded.unwrap_or(created) < since && created_before.is_none_or(|b| created < b)
}

/// REQ-AF-SEARCH-030: the client checksum of `kind` is missing or differs.
pub fn checksum_is_bad(server: Option<&str>, client: Option<&str>) -> bool {
    match (server, client) {
        (_, None) => true,
        (Some(s), Some(c)) => !s.trim().eq_ignore_ascii_case(c.trim()),
        (None, Some(_)) => true,
    }
}

// --------------------------------------------------------------- handlers ---

/// `GET api/search/artifact?name=` (REQ-AF-SEARCH-020/021/033).
pub async fn artifact(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let term = quick_term(param(&q, "name"))?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let filter = ItemFilter {
        name_like: vec![like_of_wildcard(&term)],
        ..Default::default()
    };
    let items = ctx.items(&repos_param(&q), &filter, false).await?;
    let detail = Detail::of(&headers);
    Ok(results(
        sorted(items)
            .iter()
            .filter(|i| wildcard(&term, &i.item.name))
            .map(|i| result_row(&ctx, i, detail))
            .collect(),
    ))
}

/// `GET api/search/prop?k=v[,v2][&k2=...]` (REQ-AF-SEARCH-022): files and
/// folders carrying every key with one of its values.
pub async fn prop(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let crit = prop_criteria(&q)?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let items = ctx
        .items(&repos_param(&q), &ItemFilter::default(), true)
        .await?;
    let detail = Detail::of(&headers);
    Ok(results(
        sorted(items)
            .iter()
            .filter(|i| props_match(&i.item.properties, &crit))
            .map(|i| result_row(&ctx, i, detail))
            .collect(),
    ))
}

/// `GET api/search/checksum?md5|sha1|sha256=` (REQ-AF-SEARCH-023).
pub async fn checksum(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let filter = ItemFilter {
        md5: checksum_value(&q, "md5")?,
        sha1: checksum_value(&q, "sha1")?,
        sha256: checksum_value(&q, "sha256")?,
        ..Default::default()
    };
    if filter.md5.is_none() && filter.sha1.is_none() && filter.sha256.is_none() {
        return Err(ArtifactoryError::bad_request(
            "Checksum search requires a md5, sha1 or sha256 checksum",
        ));
    }
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let items = ctx.items(&repos_param(&q), &filter, false).await?;
    let detail = Detail::of(&headers);
    Ok(results(
        sorted(items)
            .iter()
            .map(|i| result_row(&ctx, i, detail))
            .collect(),
    ))
}

/// `GET api/search/pattern?pattern=repo:path` (REQ-AF-SEARCH-024).
pub async fn pattern(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let raw = param(&q, "pattern").unwrap_or_default().trim().to_string();
    let (repo, segments) = parse_pattern(Some(&raw))?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    // The literal leading segments narrow the rows in SQL.
    let literal: Vec<&str> = segments
        .iter()
        .take(segments.len().saturating_sub(1))
        .take_while(|s| !s.contains(['*', '?']))
        .map(String::as_str)
        .collect();
    let filter = ItemFilter {
        path_prefix: (!literal.is_empty()).then(|| format!("{}/", literal.join("/"))),
        ..Default::default()
    };
    let items = ctx
        .items(std::slice::from_ref(&repo), &filter, false)
        .await?;
    let mut files: Vec<String> = items
        .iter()
        .filter(|i| i.item.repo == repo)
        .map(|i| full_path(&i.item))
        .filter(|p| pattern_matches(&segments, p))
        .collect();
    files.sort();
    Ok(json_response(json!({
        "repoUri": format!("{}/{repo}", ctx.base),
        "sourcePattern": raw,
        "files": files,
    })))
}

/// `GET api/search/creation?from=&to=` (REQ-AF-SEARCH-027).
pub async fn creation(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let from = millis_param(&q, "from")?
        .ok_or_else(|| ArtifactoryError::bad_request("The 'from' parameter is mandatory"))?;
    let to = millis_param(&q, "to")?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let filter = ItemFilter {
        created_from: Some(from),
        created_to: to,
        ..Default::default()
    };
    let items = ctx.items(&repos_param(&q), &filter, false).await?;
    if items.is_empty() {
        return Err(ArtifactoryError::not_found(NO_RESULTS));
    }
    let detail = Detail::of(&headers);
    Ok(results(
        sorted(items)
            .iter()
            .map(|i| {
                let mut row = result_row(&ctx, i, detail);
                row.insert("created".into(), json!(eval::iso(i.item.created)));
                row
            })
            .collect(),
    ))
}

/// `GET api/search/dates?dateFields=&from=&to=` (REQ-AF-SEARCH-028).
pub async fn dates(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let fields = date_fields(param(&q, "dateFields"))?;
    let from = millis_param(&q, "from")?;
    let to = millis_param(&q, "to")?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let items = sorted(
        ctx.items(&repos_param(&q), &ItemFilter::default(), false)
            .await?,
    );
    let wants_stats = fields.iter().any(|f| f.contains("Downloaded"));
    let stats = if wants_stats {
        load_stats(&ctx, &items).await?
    } else {
        Default::default()
    };
    let detail = Detail::of(&headers);
    let mut rows = Vec::new();
    for i in &items {
        let s = stats.get(&stat_key(i)).cloned().unwrap_or_default();
        let value = |f: &str| match f {
            "created" => Some(i.item.created),
            "lastModified" => Some(i.item.modified),
            "lastDownloaded" => s.last_downloaded,
            _ => s.remote_last_downloaded,
        };
        if !fields.iter().any(|f| in_range(value(f), from, to)) {
            continue;
        }
        let mut row = result_row(&ctx, i, detail);
        for f in &fields {
            row.insert(f.clone(), json!(value(f).map(eval::iso)));
        }
        rows.push(row);
    }
    Ok(results(rows))
}

type StatKey = super::super::storage_ext::stats::ItemKey;
type Stats = std::collections::HashMap<StatKey, super::super::storage_ext::stats::DownloadStats>;

fn stat_key(i: &LoadedItem) -> StatKey {
    (i.repo_id, full_path(&i.item))
}

async fn load_stats(ctx: &Ctx<'_>, items: &[LoadedItem]) -> ApiResult<Stats> {
    let keys: Vec<StatKey> = items.iter().map(stat_key).collect();
    super::super::storage_ext::stats::load(&ctx.state.db, &keys)
        .await
        .map_err(super::super::aql::db_err)
}

/// `GET api/search/usage?notUsedSince=&createdBefore=` (REQ-AF-SEARCH-029),
/// counters from the plan 1.4 download statistics.
pub async fn usage(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let since = millis_param(&q, "notUsedSince")?.ok_or_else(|| {
        ArtifactoryError::bad_request("The 'notUsedSince' parameter is mandatory")
    })?;
    let created_before = millis_param(&q, "createdBefore")?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let filter = ItemFilter {
        created_to: Some(since),
        ..Default::default()
    };
    let items = sorted(ctx.items(&repos_param(&q), &filter, false).await?);
    let stats = load_stats(&ctx, &items).await?;
    let detail = Detail::of(&headers);
    let iso_or_empty = |t: Option<DateTime<Utc>>| t.map(eval::iso).unwrap_or_default();
    let rows: Vec<Map<String, Value>> = items
        .iter()
        .filter_map(|i| {
            let s = stats.get(&stat_key(i)).cloned().unwrap_or_default();
            if !unused_since(i.item.created, s.last_downloaded, since, created_before) {
                return None;
            }
            let mut row = result_row(&ctx, i, detail);
            row.insert(
                "lastDownloaded".into(),
                json!(iso_or_empty(s.last_downloaded)),
            );
            row.insert("downloadCount".into(), json!(s.downloads));
            row.insert(
                "remoteLastDownloaded".into(),
                json!(iso_or_empty(s.remote_last_downloaded)),
            );
            row.insert("remoteDownloadCount".into(), json!(s.remote_downloads));
            Some(row)
        })
        .collect();
    if rows.is_empty() {
        return Err(ArtifactoryError::not_found(NO_RESULTS));
    }
    Ok(results(rows))
}

/// `GET api/search/badChecksum?type=md5|sha1` (REQ-AF-SEARCH-030): server
/// checksums (plan 1.3) against the ones the client sent at deploy (1.1).
pub async fn bad_checksum_search(ctx: &Ctx<'_>, q: &[(String, String)]) -> ApiResult<Response> {
    let kind = param(q, "type").unwrap_or_default().to_ascii_lowercase();
    let (server_key, client_key) = match kind.as_str() {
        "md5" => ("serverMd5", "clientMd5"),
        "sha1" => ("serverSha1", "clientSha1"),
        _ => {
            return Err(ArtifactoryError::bad_request(
                "The 'type' parameter must be md5 or sha1",
            ))
        }
    };
    let items = sorted(
        ctx.items(&repos_param(q), &ItemFilter::default(), false)
            .await?,
    );
    let rows: Vec<Map<String, Value>> = items
        .iter()
        .filter_map(|i| {
            let (server, client) = if kind == "md5" {
                (i.item.md5.as_deref(), i.original_md5.as_deref())
            } else {
                (i.item.sha1.as_deref(), i.original_sha1.as_deref())
            };
            if !checksum_is_bad(server, client) {
                return None;
            }
            let mut row = Map::new();
            row.insert("uri".into(), json!(ctx.storage_uri(&i.item)));
            row.insert(server_key.into(), json!(server.unwrap_or_default()));
            row.insert(client_key.into(), json!(client.unwrap_or_default()));
            Some(row)
        })
        .collect();
    Ok(json_response(
        json!({ "limitReached": false, "results": rows }),
    ))
}

pub async fn bad_checksum(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    bad_checksum_search(&ctx, &q).await
}

/// `GET api/search/license` (REQ-AF-SEARCH-031): no license analysis runs
/// here, so nothing is ever unapproved or unknown.
pub async fn license(CompatUser(_user): CompatUser) -> Response {
    results(Vec::new())
}

/// `GET api/search/archive` (REQ-AF-SEARCH-031): removed on the original.
pub async fn archive(CompatUser(_user): CompatUser, uri: Uri) -> ApiResult<Response> {
    Err(ArtifactoryError::not_found(format!(
        "Not Found: {}",
        uri.path()
    )))
}

/// `GET api/search/dependency?sha1=` (REQ-AF-SEARCH-032): the published
/// builds that declare a dependency with that checksum.
pub async fn dependency(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let sha1 = valid_sha1(param(&q, "sha1"))?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let viewer = match super::super::builds::viewer(
        &state,
        &auth,
        &user,
        presented_secret(&headers),
    )
    .await
    {
        Ok(v) => v,
        Err(refusal) => return Ok(refusal),
    };
    // The visibility filter runs before the cap, so runs the caller cannot
    // see never use up the result limit (minor finding of the wave-core
    // review); the rows are streamed, not loaded at once.
    use futures::TryStreamExt as _;
    let mut rows = arsenal_store::query_as::<_, (String, String, Value, Option<uuid::Uuid>)>(
        "SELECT name, number, body, created_by FROM compat_build_info \
         WHERE body::text ILIKE '%' || $1 || '%' ESCAPE '\\' ORDER BY name, started DESC",
    )
    .bind(crate::api::handlers::escape_like_literal(&sha1))
    .fetch(&state.db);
    let mut found: Vec<Map<String, Value>> = Vec::new();
    while let Some((name, number, body, owner)) =
        rows.try_next().await.map_err(super::super::aql::db_err)?
    {
        if !(viewer.sees(&name, &number, owner) && declares_dependency(&body, &sha1)) {
            continue;
        }
        let mut row = Map::new();
        row.insert(
            "uri".into(),
            json!(format!(
                "{}/api/build/{}/{}",
                ctx.base,
                urlencoding::encode(&name),
                urlencoding::encode(&number)
            )),
        );
        found.push(row);
        if found.len() >= DEPENDENCY_CAP {
            break;
        }
    }
    Ok(results(found))
}

/// Most builds a dependency search lists.
const DEPENDENCY_CAP: usize = 1000;

/// Whether a build-info declares a dependency with SHA-1 `sha1`.
pub fn declares_dependency(body: &Value, sha1: &str) -> bool {
    body["modules"].as_array().is_some_and(|modules| {
        modules.iter().any(|m| {
            m["dependencies"].as_array().is_some_and(|deps| {
                deps.iter().any(|d| {
                    d["sha1"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case(sha1))
                })
            })
        })
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn p(k: &str, v: &str) -> (String, String) {
        (k.to_string(), v.to_string())
    }

    #[test]
    fn quick_term_refuses_empty_and_wildcard_only() {
        assert_eq!(quick_term(Some("*.jar")).unwrap(), "*.jar");
        let empty = quick_term(None).unwrap_err();
        assert!(format!("{empty:?}").contains("empty"));
        let wild = quick_term(Some("*?")).unwrap_err();
        assert!(format!("{wild:?}").contains("wildcard"));
    }

    #[test]
    fn property_search_ands_keys_and_expands_values() {
        let props = vec![p("color", "red"), p("size", "s")];
        let crit = prop_criteria(&[p("color", "r*"), p("repos", "x")]).unwrap();
        assert_eq!(crit.len(), 1);
        assert!(props_match(&props, &crit));
        let both = prop_criteria(&[p("color", "red"), p("size", "s")]).unwrap();
        assert!(props_match(&props, &both));
        let miss = prop_criteria(&[p("color", "blue"), p("size", "s")]).unwrap();
        assert!(!props_match(&props, &miss));
        let any = prop_criteria(&[p("color", "blue,red")]).unwrap();
        assert!(props_match(&props, &any));
        assert!(prop_criteria(&[p("repos", "x")]).is_err());
    }

    #[test]
    fn pattern_matches_per_segment_and_refuses_double_star() {
        let (repo, seg) = parse_pattern(Some("r:*/*.jar")).unwrap();
        assert_eq!(repo, "r");
        assert!(pattern_matches(&seg, "dir/b.jar"));
        assert!(!pattern_matches(&seg, "dir/sub/a.jar"));
        assert!(!pattern_matches(&seg, "b.jar"));
        let err = parse_pattern(Some("r:dir/**/*.txt")).unwrap_err();
        assert!(format!("{err:?}").contains("**"));
        assert!(parse_pattern(Some("nocolon")).is_err());
    }

    #[test]
    fn sha1_must_be_forty_hex_digits() {
        assert!(valid_sha1(Some(&"a".repeat(40))).is_ok());
        let err = valid_sha1(Some("abc")).unwrap_err();
        assert!(format!("{err:?}").contains("SHA-1"));
        assert!(valid_sha1(None).is_err());
    }

    #[test]
    fn date_fields_are_mandatory_and_known() {
        assert_eq!(
            date_fields(Some("created,lastModified")).unwrap(),
            vec!["created", "lastModified"]
        );
        assert!(date_fields(None).is_err());
        assert!(date_fields(Some("bogus")).is_err());
    }

    #[test]
    fn usage_counts_creation_when_never_downloaded() {
        let t = |s: i64| Utc.timestamp_opt(s, 0).unwrap();
        assert!(unused_since(t(10), None, t(20), None));
        assert!(!unused_since(t(30), None, t(20), None));
        assert!(!unused_since(t(10), Some(t(25)), t(20), None));
        assert!(unused_since(t(10), Some(t(15)), t(20), None));
        assert!(!unused_since(t(10), None, t(20), Some(t(5))));
    }

    #[test]
    fn checksum_is_bad_when_missing_or_different() {
        assert!(checksum_is_bad(Some("ab"), None));
        assert!(checksum_is_bad(Some("ab"), Some("cd")));
        assert!(!checksum_is_bad(Some("ab"), Some("AB")));
    }

    #[test]
    fn dependency_found_by_module_sha1() {
        let body = json!({"modules":[{"dependencies":[{"id":"x","sha1":"ABC"}]}]});
        assert!(declares_dependency(&body, "abc"));
        assert!(!declares_dependency(&body, "def"));
        assert!(!declares_dependency(&json!({}), "abc"));
    }

    #[test]
    fn date_range_is_inclusive_and_open_ended() {
        let t = |s: i64| Some(Utc.timestamp_opt(s, 0).unwrap());
        assert!(in_range(t(5), t(5), t(5)));
        assert!(in_range(t(5), None, None));
        assert!(!in_range(t(5), t(6), None));
        assert!(!in_range(None, None, None));
    }
}
