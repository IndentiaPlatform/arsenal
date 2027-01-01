//! What a Nexus cleanup policy selects (N2.4, REQ-NEXUS-REPOS-141, 143,
//! 144): the criteria each format offers, the criteria model, the pure
//! `cleanup_select` shared by the previews and the run, and the preview
//! endpoints `POST .../preview/components` and
//! `GET .../preview/components/csv`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{header, StatusCode, Uri},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use regex::Regex;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::authz::Authz;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json as nexus_json;

use super::{cleanup, formats, handlers};

/// The format id that applies to every format.
pub const ANY_FORMAT: &str = "*";

const FULL: &[&str] = &[
    "regex",
    "isPrerelease",
    "retain",
    "sortBy",
    "lastDownloaded",
    "lastBlobUpdated",
];
const NO_PRERELEASE: &[&str] = &[
    "regex",
    "retain",
    "sortBy",
    "lastDownloaded",
    "lastBlobUpdated",
];
const NO_RETAIN: &[&str] = &["regex", "isPrerelease", "lastDownloaded", "lastBlobUpdated"];
const DATES: &[&str] = &["lastDownloaded", "lastBlobUpdated"];
const REGEX_DATES: &[&str] = &["regex", "lastDownloaded", "lastBlobUpdated"];

/// The criteria `format` offers (REQ-NEXUS-REPOS-141); `None` for an
/// unknown format.
pub fn available_criteria(format: &str) -> Option<&'static [&'static str]> {
    Some(match format {
        ANY_FORMAT | cleanup::ALL_FORMATS => DATES,
        "apt" | "go" | "helm" | "npm" | "nuget" | "pub" | "pypi" | "rubygems" | "swift"
        | "terraform" | "yum" => FULL,
        "huggingface" => NO_PRERELEASE,
        "maven2" => NO_RETAIN,
        "gitlfs" => DATES,
        f if formats::by_name(f).is_some() => REGEX_DATES,
        _ => return None,
    })
}

/// `GET /internal/cleanup-policies/criteria/formats`: `*` first, then one
/// entry per format.
pub fn criteria_formats() -> Value {
    let mut out = vec![json!({
        "id": ANY_FORMAT, "name": "All Formats", "availableCriteria": DATES,
    })];
    out.extend(formats::FORMATS.iter().map(|f| {
        json!({
            "id": f.name, "name": f.name,
            "availableCriteria": available_criteria(f.name).unwrap_or(DATES),
        })
    }));
    Value::Array(out)
}

/// The criterion name (`availableCriteria`) a request key stands for.
pub fn criterion_of(key: &str) -> Option<&'static str> {
    Some(match key {
        "criteriaAssetRegex" => "regex",
        "criteriaReleaseType" => "isPrerelease",
        "retain" => "retain",
        "sortBy" => "sortBy",
        "criteriaLastDownloaded" => "lastDownloaded",
        "criteriaLastBlobUpdated" => "lastBlobUpdated",
        _ => return None,
    })
}

/// True when every criterion set in `criteria` is offered by `format`.
pub fn offered(format: &str, criteria: &Map<String, Value>) -> bool {
    let Some(avail) = available_criteria(format) else {
        return false;
    };
    criteria
        .iter()
        .filter(|(_, v)| !v.is_null())
        .filter_map(|(k, _)| criterion_of(k))
        .all(|c| avail.contains(&c))
}

pub const RELEASE_TYPE_CLASS: &str = "org.sonatype.nexus.cleanup.storage.CleanupPolicyReleaseType";
pub const RELEASE_TYPES: &[&str] = &["RELEASES", "PRERELEASES"];

/// Java's `PatternSyntaxException.getMessage()` for a pattern the `regex`
/// crate refuses: `<description> near index <i>\n<pattern>\n<spaces>^`.
pub fn java_regex_error(pattern: &str, err: &regex::Error) -> String {
    let text = err.to_string();
    let lines: Vec<&str> = text.lines().collect();
    // "regex parse error:", "    <pattern>", "    <caret>", "error: <msg>"
    let rust_msg = lines
        .iter()
        .rev()
        .find_map(|l| l.strip_prefix("error: "))
        .unwrap_or(text.as_str());
    let offset = lines
        .iter()
        .find(|l| l.trim_start().starts_with('^'))
        .map(|l| l.find('^').unwrap_or(4).saturating_sub(4))
        .unwrap_or(0);
    let len = pattern.chars().count();
    let (desc, index) = match rust_msg {
        "unclosed character class" => (
            "Unclosed character class".to_string(),
            len.saturating_sub(1),
        ),
        "unclosed group" => ("Unclosed group".to_string(), len),
        "unopened group" => (
            "Unmatched closing ')'".to_string(),
            offset.saturating_sub(1),
        ),
        "repetition operator missing expression" => {
            let c = pattern.chars().nth(offset).unwrap_or('*');
            (format!("Dangling meta character '{c}'"), offset)
        }
        other => {
            let mut c = other.chars();
            let desc = match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            };
            (desc, offset)
        }
    };
    // Java appends the caret line only when the index lies inside the
    // pattern (`PatternSyntaxException.getMessage`).
    if index < len {
        format!(
            "{desc} near index {index}\n{pattern}\n{}^",
            " ".repeat(index)
        )
    } else {
        format!("{desc} near index {index}\n{pattern}")
    }
}

/// Compile a cleanup regex the way Java's `Pattern.matches` applies it
/// (the whole path must match).
pub fn compile(pattern: &str) -> Result<Regex, String> {
    Regex::new(pattern)
        .and_then(|_| Regex::new(&format!("^(?:{pattern})$")))
        .map_err(|e| java_regex_error(pattern, &e))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Date,
    Version,
}

/// Criteria in force, parsed from the stored/sent JSON.
#[derive(Debug, Clone, Default)]
pub struct Criteria {
    pub last_blob_updated: Option<i64>,
    pub last_downloaded: Option<i64>,
    /// `Some(true)` = PRERELEASES, `Some(false)` = RELEASES.
    pub prerelease: Option<bool>,
    pub regex: Option<Regex>,
    pub retain: Option<i64>,
    pub sort_by: Option<SortBy>,
}

impl Criteria {
    /// From validated criteria (unparseable values are ignored).
    pub fn from_json(c: &Map<String, Value>) -> Self {
        Self {
            last_blob_updated: c.get("criteriaLastBlobUpdated").and_then(Value::as_i64),
            last_downloaded: c.get("criteriaLastDownloaded").and_then(Value::as_i64),
            prerelease: c
                .get("criteriaReleaseType")
                .and_then(Value::as_str)
                .map(|s| s == "PRERELEASES"),
            regex: c
                .get("criteriaAssetRegex")
                .and_then(Value::as_str)
                .and_then(|p| compile(p).ok()),
            retain: c.get("retain").and_then(Value::as_i64).filter(|r| *r > 0),
            sort_by: c.get("sortBy").and_then(Value::as_str).map(|s| {
                if s == "date" {
                    SortBy::Date
                } else {
                    SortBy::Version
                }
            }),
        }
    }

    fn is_empty(&self) -> bool {
        self.last_blob_updated.is_none()
            && self.last_downloaded.is_none()
            && self.prerelease.is_none()
            && self.regex.is_none()
            && self.retain.is_none()
    }
}

/// One stored asset as the selection sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: Uuid,
    /// Always with a leading `/`.
    pub path: String,
    pub name: String,
    pub version: Option<String>,
    pub size: i64,
    pub created: DateTime<Utc>,
    pub downloaded: Option<DateTime<Utc>>,
}

/// The component an asset belongs to: `(group, name, version)`. Raw: the
/// folder, the full path, `""`.
pub fn component_of(format: &str, c: &Candidate) -> (Option<String>, String, String) {
    if format == "raw" {
        let group = match c.path.rfind('/') {
            Some(0) | None => "/".to_string(),
            Some(i) => c.path[..i].to_string(),
        };
        (Some(group), c.path.clone(), String::new())
    } else {
        (None, c.name.clone(), c.version.clone().unwrap_or_default())
    }
}

/// A pre-release version: a semver/maven qualifier or a SNAPSHOT.
pub fn is_prerelease(version: &str) -> bool {
    let v = version.to_ascii_lowercase();
    v.contains('-')
        || v.contains("snapshot")
        || ["alpha", "beta", "rc", "dev", "pre", "a", "b"]
            .iter()
            .any(|q| {
                v.split(|ch: char| !ch.is_ascii_alphabetic())
                    .any(|part| part == *q)
            })
        || v.chars()
            .zip(v.chars().skip(1))
            .any(|(a, b)| a.is_ascii_digit() && b.is_ascii_alphabetic())
}

/// Compare versions numerically by part (`1.10` > `1.9`).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parts = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (pa, pb) = (parts(a), parts(b));
    for (x, y) in pa.iter().zip(pb.iter()) {
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(m), Ok(n)) => m.cmp(&n),
            _ => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    pa.len().cmp(&pb.len())
}

/// A component name: `(group, name)`.
type NameKey = (Option<String>, String);

/// An asset row: id, path, name, version, size, created, last downloaded.
type AssetRow = (
    Uuid,
    String,
    String,
    Option<String>,
    i64,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

/// The assets `criteria` selects among `items` (a policy without criteria
/// selects nothing). `retain` keeps the newest `retain` versions of each
/// component name (by date or by version) out of the selection.
pub fn cleanup_select<'a>(
    criteria: &Criteria,
    format: &str,
    now: DateTime<Utc>,
    items: &'a [Candidate],
) -> Vec<&'a Candidate> {
    if criteria.is_empty() {
        return Vec::new();
    }
    let before = |days: i64| now - Duration::days(days);
    let picked: Vec<&Candidate> = items
        .iter()
        .filter(|c| {
            criteria
                .last_blob_updated
                .is_none_or(|d| c.created <= before(d))
        })
        .filter(|c| {
            criteria
                .last_downloaded
                .is_none_or(|d| c.downloaded.unwrap_or(c.created) <= before(d))
        })
        .filter(|c| criteria.regex.as_ref().is_none_or(|r| r.is_match(&c.path)))
        .filter(|c| {
            criteria
                .prerelease
                .is_none_or(|pre| is_prerelease(c.version.as_deref().unwrap_or("")) == pre)
        })
        .collect();
    let Some(retain) = criteria.retain else {
        return picked;
    };
    // newest versions per (group, name)
    let mut by_name: BTreeMap<NameKey, Vec<(String, DateTime<Utc>)>> = BTreeMap::new();
    for c in &picked {
        let (g, n, v) = component_of(format, c);
        let e = by_name.entry((g, n)).or_default();
        match e.iter_mut().find(|(ver, _)| *ver == v) {
            Some(slot) => slot.1 = slot.1.max(c.created),
            None => e.push((v, c.created)),
        }
    }
    let mut kept: HashSet<(Option<String>, String, String)> = HashSet::new();
    for ((g, n), mut versions) in by_name {
        match criteria.sort_by.unwrap_or(SortBy::Version) {
            SortBy::Date => versions.sort_by_key(|a| std::cmp::Reverse(a.1)),
            SortBy::Version => versions.sort_by(|a, b| compare_versions(&b.0, &a.0)),
        }
        for (v, _) in versions.into_iter().take(retain as usize) {
            kept.insert((g.clone(), n.clone(), v));
        }
    }
    picked
        .into_iter()
        .filter(|c| !kept.contains(&component_of(format, c)))
        .collect()
}

/// The JSON preview components (de-duplicated, in asset order).
pub fn preview_components(repo: &str, format: &str, selected: &[&Candidate]) -> Vec<Value> {
    let mut seen = HashSet::new();
    selected
        .iter()
        .map(|c| component_of(format, c))
        .filter(|k| seen.insert(k.clone()))
        .map(|(group, name, version)| {
            json!({
                "id": null, "repository": repo, "format": format, "group": group,
                "name": name, "version": version, "assets": null,
            })
        })
        .collect()
}

pub const CSV_HEADER: &str = "Namespace,Name,Version,Path,Blob Store Name,Asset Size,\
Downloaded Date ISO-8601,Published Date ISO-8601";

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The CSV preview: the header, then one line per selected asset.
pub fn preview_csv(format: &str, selected: &[&Candidate]) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    for c in selected {
        let (group, name, version) = component_of(format, c);
        let row = [
            csv_field(group.as_deref().unwrap_or("")),
            csv_field(&name),
            csv_field(&version),
            csv_field(&c.path),
            String::new(),
            c.size.to_string(),
            c.downloaded.map(iso).unwrap_or_default(),
            iso(c.created),
        ];
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

/// The live assets of a repository.
pub async fn candidates(
    db: &StorePool,
    repository_id: Uuid,
) -> arsenal_store::Result<Vec<Candidate>> {
    let rows: Vec<AssetRow> = arsenal_store::query_as(
        "SELECT a.id, a.path, a.name, a.version, a.size_bytes, a.created_at, \
                    (SELECT MAX(ds.downloaded_at) FROM download_statistics ds \
                      WHERE ds.artifact_id = a.id) \
             FROM artifacts a WHERE a.repository_id = $1 AND a.is_deleted = false \
             ORDER BY a.path",
    )
    .bind(repository_id)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, path, name, version, size, created, downloaded)| Candidate {
                id,
                path: format!("/{}", path.trim_start_matches('/')),
                name,
                version,
                size,
                created,
                downloaded,
            },
        )
        .collect())
}

/// Validate the criteria of a preview request (the policy's criteria
/// rules, ids under `previewXO`).
fn preview_criteria(body: &Map<String, Value>) -> NexusResult<Map<String, Value>> {
    let mut v = nexus_json::Violations::new("previewXO");
    let criteria = cleanup::parse_criteria(body, &mut v)?;
    v.finish()?;
    Ok(criteria)
}

/// Resolve the repository of a preview and select its assets.
async fn select(
    state: &SharedState,
    body: &Map<String, Value>,
) -> NexusResult<(String, String, Vec<Candidate>, Criteria)> {
    let Some(repo) = body
        .get("repository")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    else {
        return Err(NexusError::validation([(
            "previewXO.repository",
            "must not be empty",
        )]));
    };
    let criteria = preview_criteria(body)?;
    let Some(r) = handlers::find(state, repo).await? else {
        return Err(NexusError::siesta(StatusCode::NOT_FOUND));
    };
    let items = candidates(&state.db, r.repo.id)
        .await
        .map_err(cleanup::db_err)?;
    Ok((
        r.repo.key.clone(),
        r.format.clone(),
        items,
        Criteria::from_json(&criteria),
    ))
}

/// `POST /internal/cleanup-policies/preview/components` (REQ-NEXUS-REPOS-143).
pub async fn preview(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(r) = cleanup::require(&authz, &user, "read", &uri).await {
        return r;
    }
    let run = async {
        if body.iter().all(u8::is_ascii_whitespace) {
            return Err(NexusError::validation([("previewXO", "must not be null")]));
        }
        let body: Map<String, Value> = nexus_json::parse(&body)?;
        let (repo, format, items, criteria) = select(&state, &body).await?;
        let chosen = cleanup_select(&criteria, &format, Utc::now(), &items);
        Ok(json!({ "total": -1, "results": preview_components(&repo, &format, &chosen) }))
    };
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// Query parameters as a request body (numbers where the key is numeric).
pub fn query_body(q: &HashMap<String, String>) -> Map<String, Value> {
    q.iter()
        .map(|(k, v)| {
            let numeric = matches!(
                k.as_str(),
                "criteriaLastBlobUpdated" | "criteriaLastDownloaded" | "retain"
            );
            let val = match v.parse::<i64>() {
                Ok(n) if numeric => json!(n),
                _ => json!(v),
            };
            (k.clone(), val)
        })
        .collect()
}

/// `GET /internal/cleanup-policies/preview/components/csv` (REQ-NEXUS-REPOS-144).
pub async fn preview_csv_handler(
    State(state): State<SharedState>,
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(r) = cleanup::require(&authz, &user, "read", &uri).await {
        return r;
    }
    let run = async {
        let body = query_body(&q);
        let (_, format, items, criteria) = select(&state, &body).await?;
        let chosen = cleanup_select(&criteria, &format, Utc::now(), &items);
        Ok::<_, NexusError>(preview_csv(&format, &chosen))
    };
    match run.await {
        Ok(csv) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=cleanup-preview.csv",
                ),
            ],
            csv,
        )
            .into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /internal/cleanup-policies/criteria/formats` (REQ-NEXUS-REPOS-141).
pub async fn formats_handler(
    user: NexusUser,
    axum::Extension(authz): axum::Extension<Authz>,
    uri: Uri,
) -> Response {
    if let Err(r) = cleanup::require(&authz, &user, "read", &uri).await {
        return r;
    }
    Json(criteria_formats()).into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn cand(path: &str, version: Option<&str>, age_days: i64, dl_days: Option<i64>) -> Candidate {
        let now = Utc::now();
        Candidate {
            id: Uuid::new_v4(),
            path: path.into(),
            name: path.trim_start_matches('/').into(),
            version: version.map(str::to_string),
            size: 6,
            created: now - Duration::days(age_days),
            downloaded: dl_days.map(|d| now - Duration::days(d)),
        }
    }

    #[test]
    fn formats_table() {
        let t = criteria_formats();
        let a = t.as_array().unwrap();
        assert_eq!(a.len(), formats::FORMATS.len() + 1);
        assert_eq!(a[0]["id"], "*");
        assert_eq!(a[0]["name"], "All Formats");
        let crit = |id: &str| {
            a.iter()
                .find(|e| e["id"] == id)
                .map(|e| e["availableCriteria"].clone())
                .unwrap()
        };
        assert_eq!(crit("npm"), json!(FULL));
        assert_eq!(crit("maven2"), json!(NO_RETAIN));
        assert_eq!(crit("huggingface"), json!(NO_PRERELEASE));
        // `oci` offers the regex criterion too: a docker/oci cache policy needs
        // it to target a family of images inside the one shared repository.
        assert_eq!(crit("oci"), json!(REGEX_DATES));
        assert_eq!(crit("raw"), json!(REGEX_DATES));
        assert!(available_criteria("nope").is_none());
    }

    #[test]
    fn offered_criteria_per_format() {
        assert!(offered("raw", &obj(json!({"criteriaAssetRegex": "x"}))));
        assert!(!offered("raw", &obj(json!({"retain": 3}))));
        assert!(!offered(
            "raw",
            &obj(json!({"criteriaReleaseType": "RELEASES"}))
        ));
        assert!(!offered("maven2", &obj(json!({"retain": 3}))));
        assert!(!offered("*", &obj(json!({"criteriaAssetRegex": "x"}))));
        assert!(offered("*", &obj(json!({"criteriaLastDownloaded": 5}))));
        assert!(offered(
            "npm",
            &obj(json!({"retain": 3, "sortBy": "date", "criteriaAssetRegex": null}))
        ));
        assert!(!offered("nope", &Map::new()));
    }

    #[test]
    fn java_regex_texts() {
        let e = compile("([").unwrap_err();
        assert_eq!(e, "Unclosed character class near index 1\n([\n ^");
        let e = compile("(ab").unwrap_err();
        assert_eq!(e, "Unclosed group near index 3\n(ab");
        let e = compile("*a").unwrap_err();
        assert!(
            e.starts_with("Dangling meta character '*' near index 0"),
            "{e}"
        );
        assert!(compile(".*\\.txt").unwrap().is_match("/dir/a.txt"));
        assert!(!compile("a").unwrap().is_match("/dir/a.txt"));
    }

    #[test]
    fn selection_by_dates_and_regex() {
        let items = vec![
            cand("/dir/a.txt", None, 0, None),
            cand("/dir/b.bin", None, 10, None),
            cand("/dir/c.bin", None, 10, Some(1)),
        ];
        let now = Utc::now();
        let sel = |c: Value| {
            cleanup_select(&Criteria::from_json(&obj(c)), "raw", now, &items)
                .iter()
                .map(|c| c.path.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(sel(json!({"criteriaLastBlobUpdated": 0})).len(), 3);
        assert_eq!(
            sel(json!({"criteriaLastBlobUpdated": 5})),
            ["/dir/b.bin", "/dir/c.bin"]
        );
        assert_eq!(sel(json!({"criteriaLastDownloaded": 5})), ["/dir/b.bin"]);
        assert_eq!(sel(json!({"criteriaLastDownloaded": 1})).len(), 2);
        assert_eq!(
            sel(json!({"criteriaAssetRegex": ".*\\.txt"})),
            ["/dir/a.txt"]
        );
        assert!(sel(json!({})).is_empty());
    }

    #[test]
    fn selection_by_release_type_and_retain() {
        let now = Utc::now();
        let mut items = vec![
            cand("/p/1.0.0", Some("1.0.0"), 30, None),
            cand("/p/1.10.0", Some("1.10.0"), 20, None),
            cand("/p/1.9.0", Some("1.9.0"), 10, None),
            cand("/p/2.0.0-rc.1", Some("2.0.0-rc.1"), 1, None),
        ];
        for i in &mut items {
            i.name = "p".into();
        }
        let sel = |c: Value| {
            cleanup_select(&Criteria::from_json(&obj(c)), "npm", now, &items)
                .iter()
                .map(|c| c.version.clone().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sel(json!({"criteriaReleaseType": "PRERELEASES"})),
            ["2.0.0-rc.1"]
        );
        assert_eq!(sel(json!({"criteriaReleaseType": "RELEASES"})).len(), 3);
        // keep the two highest versions: 2.0.0-rc.1, 1.10.0
        assert_eq!(
            sel(json!({"retain": 2, "sortBy": "version"})),
            ["1.0.0", "1.9.0"]
        );
        // keep the two newest: 2.0.0-rc.1 and 1.9.0
        assert_eq!(
            sel(json!({"retain": 2, "sortBy": "date"})),
            ["1.0.0", "1.10.0"]
        );
    }

    #[test]
    fn versions_and_prereleases() {
        assert_eq!(compare_versions("1.10", "1.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.0", "1.0.1"), Ordering::Less);
        assert_eq!(compare_versions("2", "2"), Ordering::Equal);
        assert!(is_prerelease("1.0-SNAPSHOT"));
        assert!(is_prerelease("2.0.0b1"));
        assert!(is_prerelease("1.0.0-beta"));
        assert!(!is_prerelease("1.2.3"));
        assert!(!is_prerelease(""));
    }

    #[test]
    fn raw_components_and_csv() {
        let c = cand("/dir/a.txt", None, 0, None);
        assert_eq!(
            component_of("raw", &c),
            (Some("/dir".into()), "/dir/a.txt".into(), String::new())
        );
        let top = cand("/a.txt", None, 0, None);
        assert_eq!(component_of("raw", &top).0.as_deref(), Some("/"));
        let p = preview_components("r", "raw", &[&c, &c]);
        assert_eq!(p.len(), 1);
        assert_eq!(
            p[0],
            json!({"id": null, "repository": "r", "format": "raw", "group": "/dir",
                   "name": "/dir/a.txt", "version": "", "assets": null})
        );
        let csv = preview_csv("raw", &[&c]);
        let mut lines = csv.lines();
        assert_eq!(lines.next(), Some(CSV_HEADER));
        let row = lines.next().unwrap();
        assert!(row.starts_with("/dir,/dir/a.txt,,/dir/a.txt,,6,,"), "{row}");
        assert!(row.ends_with('Z'));
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("q\""), "\"q\"\"\"");
    }

    #[test]
    fn query_parameters_become_a_body() {
        let q: HashMap<String, String> = [
            ("repository".to_string(), "r".to_string()),
            ("criteriaLastDownloaded".to_string(), "5".to_string()),
            ("criteriaAssetRegex".to_string(), "1".to_string()),
        ]
        .into();
        let b = query_body(&q);
        assert_eq!(b["criteriaLastDownloaded"], json!(5));
        assert_eq!(b["criteriaAssetRegex"], json!("1"));
        assert_eq!(b["repository"], json!("r"));
    }
}
