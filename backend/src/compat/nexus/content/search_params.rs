//! Query-parameter parsing of the search API (N3.2), pure and unit-tested.
//!
//! Search parameter validation error texts for the compatibility API
//! (REQ-NEXUS-CONTENT-012..017, 090..093):
//! - `/v1/search`, `/v1/search/assets[/download]`: invalid `sort` → 400
//!   validation array with id `sort`; invalid `direction` → 400 single star
//!   object; a trailing wildcard with fewer than 3 characters before it → 400
//!   validation array with id `*`; a non-integer `timeout` → Siesta 404 (the
//!   parameter cannot be bound); an unparseable timestamp → 500 (never 200).
//! - `/v1/search/versions`: `ValidationErrorXO{...}` text bodies.
//! - `/v1/search/repositories`: `{"id":"*","message":"Missing required parameter: <p>"}`.

use axum::http::StatusCode;
use chrono::{DateTime, Utc};

use crate::compat::nexus::error::{NexusError, NexusResult};

/// The raw `(key, value)` pairs of a query string, in order.
pub fn pairs(raw: Option<&str>) -> Vec<(String, String)> {
    url::form_urlencoded::parse(raw.unwrap_or("").as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

/// The last non-empty value of `key`.
fn get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .rev()
        .find(|(k, v)| k == key && !v.is_empty())
        .map(|(_, v)| v.as_str())
}

/// Sort field of `/v1/search*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortField {
    Group,
    Name,
    Version,
    Repository,
}

/// `asc` / `desc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Asc,
    Desc,
}

fn direction_of(s: &str) -> Option<Direction> {
    match s.to_ascii_lowercase().as_str() {
        "asc" => Some(Direction::Asc),
        "desc" => Some(Direction::Desc),
        _ => None,
    }
}

fn direction_text(d: &str) -> String {
    format!("\"{d}\" is not a valid sort direction. Supported values are: ASC, DESC")
}

/// A value filter: exact (case-insensitive) or a `*` wildcard pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern(String);

pub const WILDCARD_TEXT: &str = "3 characters or more are required with a trailing wildcard (*)";

impl Pattern {
    /// `v` as a filter; a trailing `*` needs at least three characters
    /// before it.
    pub fn parse(v: &str) -> NexusResult<Self> {
        if let Some(stem) = v.strip_suffix('*') {
            if stem.trim_end_matches('*').chars().count() < 3 {
                return Err(NexusError::validation([("*", WILDCARD_TEXT)]));
            }
        }
        Ok(Self(v.to_lowercase()))
    }

    /// Whether `s` matches (case-insensitively; `*` is any run of characters).
    pub fn matches(&self, s: &str) -> bool {
        glob(&self.0, &s.to_lowercase())
    }
}

fn glob(p: &str, s: &str) -> bool {
    match p.split_once('*') {
        None => p == s,
        Some((head, rest)) => {
            let Some(mut tail) = s.strip_prefix(head) else {
                return false;
            };
            if rest.is_empty() {
                return true;
            }
            loop {
                if glob(rest, tail) {
                    return true;
                }
                let mut cs = tail.chars();
                if cs.next().is_none() {
                    return false;
                }
                tail = cs.as_str();
            }
        }
    }
}

/// The parameters of `/v1/search`, `/v1/search/assets` and
/// `/v1/search/assets/download`.
#[derive(Debug, Clone, Default)]
pub struct SearchParams {
    pub q: Option<String>,
    pub repository: Option<String>,
    pub format: Option<String>,
    pub group: Option<Pattern>,
    pub name: Option<Pattern>,
    pub version: Option<Pattern>,
    pub prerelease: Option<bool>,
    pub md5: Option<String>,
    pub sha1: Option<String>,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    /// `last_updated=`: the component's last modification, exactly.
    pub last_updated: Option<DateTime<Utc>>,
    /// `lastBlobUpdated=`: an asset's blob update, exactly.
    pub last_blob_updated: Option<DateTime<Utc>>,
    /// `<format>.<attribute>=` pairs (e.g. `maven.groupId`).
    pub attributes: Vec<(String, Pattern)>,
    pub sort: Option<SortField>,
    pub direction: Option<Direction>,
    pub continuation_token: Option<String>,
}

/// An ISO-8601 instant as the search takes it; anything else is the
/// 500 error (never a 200).
fn instant(key: &str, v: &str) -> NexusResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(v)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| {
            NexusError::server_text(format!(
                "java.lang.IllegalArgumentException: Invalid format for {key}: \"{v}\""
            ))
        })
}

/// The search format a `<prefix>.<attribute>` parameter belongs to.
pub fn attribute_format(prefix: &str) -> &str {
    match prefix {
        "maven" => "maven2",
        other => other,
    }
}

impl SearchParams {
    pub fn parse(pairs: &[(String, String)]) -> NexusResult<Self> {
        let pat = |k: &str| get(pairs, k).map(Pattern::parse).transpose();
        let text = |k: &str| get(pairs, k).map(str::to_string);
        if let Some(t) = get(pairs, "timeout") {
            if t.parse::<i64>().is_err() {
                return Err(NexusError::siesta(StatusCode::NOT_FOUND));
            }
        }
        let sort = match get(pairs, "sort") {
            None => None,
            Some(s) => Some(match s {
                "group" => SortField::Group,
                "name" => SortField::Name,
                "version" => SortField::Version,
                "repository" => SortField::Repository,
                other => {
                    return Err(NexusError::validation([(
                        "sort",
                        format!("Invalid sort field: '{other}'. Please use a valid sort field."),
                    )]))
                }
            }),
        };
        let direction =
            match get(pairs, "direction") {
                None => None,
                Some(d) => Some(direction_of(d).ok_or_else(|| {
                    NexusError::star_raw(StatusCode::BAD_REQUEST, direction_text(d))
                })?),
            };
        let q = match get(pairs, "q") {
            Some(v) => {
                Pattern::parse(v)?;
                Some(v.to_string())
            }
            None => None,
        };
        let mut attributes = Vec::new();
        for (k, v) in pairs {
            if v.is_empty() {
                continue;
            }
            if let Some((prefix, attr)) = k.split_once('.') {
                if !prefix.is_empty() && !attr.is_empty() {
                    attributes.push((k.clone(), Pattern::parse(v)?));
                }
            }
        }
        Ok(Self {
            q,
            repository: text("repository").or_else(|| text("repositoryName")),
            format: text("format"),
            group: pat("group")?,
            name: pat("name")?,
            version: pat("version")?,
            prerelease: get(pairs, "prerelease").map(|v| v.eq_ignore_ascii_case("true")),
            md5: text("md5").map(|s| s.to_lowercase()),
            sha1: text("sha1").map(|s| s.to_lowercase()),
            sha256: text("sha256").map(|s| s.to_lowercase()),
            sha512: text("sha512").map(|s| s.to_lowercase()),
            last_updated: get(pairs, "last_updated")
                .map(|v| instant("last_updated", v))
                .transpose()?,
            last_blob_updated: get(pairs, "lastBlobUpdated")
                .map(|v| instant("lastBlobUpdated", v))
                .transpose()?,
            attributes,
            sort,
            direction,
            continuation_token: text("continuationToken"),
        })
    }

    /// The direction results are ordered in (`version` defaults to
    /// newest first).
    pub fn effective_direction(&self) -> Direction {
        match (self.direction, self.sort) {
            (Some(d), _) => d,
            (None, Some(SortField::Version)) => Direction::Desc,
            _ => Direction::Asc,
        }
    }

    /// The format the query restricts to: `format=`, else the format of a
    /// `<format>.<attribute>` parameter.
    pub fn implied_format(&self) -> Option<String> {
        self.format.clone().or_else(|| {
            self.attributes
                .first()
                .map(|(k, _)| attribute_format(k.split('.').next().unwrap_or("")).to_string())
        })
    }
}

/// Sort field of `/v1/search/versions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionSort {
    Repositories,
    Version,
    LastUpdated,
}

/// The parameters of `/v1/search/versions`.
#[derive(Debug, Clone)]
pub struct VersionsParams {
    pub format: String,
    pub group: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub page: usize,
    pub size: usize,
    pub sort: VersionSort,
    pub direction: Direction,
}

fn xo(msg: impl Into<String>) -> NexusError {
    NexusError::xo_text(StatusCode::BAD_REQUEST, msg)
}

fn int(v: &str) -> NexusResult<i64> {
    v.parse::<i64>()
        .map_err(|_| NexusError::siesta(StatusCode::NOT_FOUND))
}

impl VersionsParams {
    pub fn parse(pairs: &[(String, String)]) -> NexusResult<Self> {
        let format = get(pairs, "format").ok_or_else(|| xo("format is required"))?;
        let size = match get(pairs, "size") {
            None => 20,
            Some(v) => int(v)?,
        };
        if !(1..=250).contains(&size) {
            return Err(xo("size must be between 1 and 250"));
        }
        let page = match get(pairs, "page") {
            None => 0,
            Some(v) => int(v)?,
        };
        if page < 0 {
            return Err(xo("page must not be negative"));
        }
        let sort = match get(pairs, "sort") {
            None | Some("version") => VersionSort::Version,
            Some("repositories") => VersionSort::Repositories,
            Some("lastUpdated") => VersionSort::LastUpdated,
            Some(_) => {
                return Err(xo(
                    "sort must be one of [repositories, version, lastUpdated]",
                ))
            }
        };
        let direction = match get(pairs, "direction") {
            None => Direction::Desc,
            Some(d) => direction_of(d).ok_or_else(|| xo(direction_text(d)))?,
        };
        Ok(Self {
            format: format.to_string(),
            group: get(pairs, "group").map(str::to_string),
            name: get(pairs, "name").map(str::to_string),
            version: get(pairs, "version").map(str::to_string),
            page: page as usize,
            size: size as usize,
            sort,
            direction,
        })
    }
}

/// The parameters of `/v1/search/repositories`.
#[derive(Debug, Clone)]
pub struct RepositoriesParams {
    pub format: String,
    pub namespace: Option<String>,
    pub name: String,
    pub version: String,
}

impl RepositoriesParams {
    pub fn parse(pairs: &[(String, String)]) -> NexusResult<Self> {
        let need = |k: &str| {
            get(pairs, k).map(str::to_string).ok_or_else(|| {
                NexusError::star_raw(
                    StatusCode::BAD_REQUEST,
                    format!("Missing required parameter: {k}"),
                )
            })
        };
        Ok(Self {
            format: need("format")?,
            namespace: get(pairs, "namespace").map(str::to_string),
            name: need("name")?,
            version: need("version")?,
        })
    }
}

/// The parameters of `/v1/search/suggest`.
#[derive(Debug, Clone)]
pub struct SuggestParams {
    pub q: Option<String>,
    pub format: Option<String>,
    pub limit: Option<usize>,
}

impl SuggestParams {
    pub fn parse(pairs: &[(String, String)]) -> NexusResult<Self> {
        let limit = match get(pairs, "limit") {
            None => None,
            Some(v) => Some(int(v)?.max(0) as usize),
        };
        Ok(Self {
            q: get(pairs, "q").map(str::to_lowercase),
            format: get(pairs, "format").map(str::to_string),
            limit,
        })
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

    fn p(q: &str) -> Vec<(String, String)> {
        pairs(Some(q))
    }

    async fn body(e: NexusError) -> (StatusCode, String) {
        let r = e.into_response();
        let s = r.status();
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let b = axum::body::to_bytes(r.into_body(), 1 << 16).await.unwrap();
        (s, String::from_utf8(b.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn invalid_sort_is_a_validation_array() {
        let e = SearchParams::parse(&p("sort=no-such-field")).unwrap_err();
        assert_eq!(
            body(e).await,
            (
                StatusCode::BAD_REQUEST,
                r#"[{"id":"sort","message":"Invalid sort field: 'no-such-field'. Please use a valid sort field."}]"#.into()
            )
        );
    }

    #[tokio::test]
    async fn invalid_direction_is_a_single_object() {
        let e = SearchParams::parse(&p("sort=version&direction=sideways")).unwrap_err();
        assert_eq!(
            body(e).await.1,
            r#"{"id":"*","message":"\"sideways\" is not a valid sort direction. Supported values are: ASC, DESC"}"#
        );
    }

    #[tokio::test]
    async fn short_trailing_wildcards_are_refused() {
        let e = SearchParams::parse(&p("version=1.*")).unwrap_err();
        assert_eq!(
            body(e).await.1,
            r#"[{"id":"*","message":"3 characters or more are required with a trailing wildcard (*)"}]"#
        );
        let ok = SearchParams::parse(&p("version=2.0*")).unwrap();
        assert!(ok.version.unwrap().matches("2.0-beta1"));
    }

    #[test]
    fn timeout_must_be_an_integer_and_timestamps_must_parse() {
        assert!(SearchParams::parse(&p("timeout=5")).is_ok());
        assert_eq!(
            SearchParams::parse(&p("timeout=x")).unwrap_err().status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            SearchParams::parse(&p("last_updated=yesterday"))
                .unwrap_err()
                .status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let t = SearchParams::parse(&p("lastBlobUpdated=2026-11-23T10:11:12.345Z")).unwrap();
        assert!(t.last_blob_updated.is_some());
    }

    #[test]
    fn aliases_attributes_and_defaults() {
        let s = SearchParams::parse(&p(
            "repositoryName=r&maven.groupId=org.ex&maven.extension=pom&sort=version",
        ))
        .unwrap();
        assert_eq!(s.repository.as_deref(), Some("r"));
        assert_eq!(s.attributes.len(), 2);
        assert_eq!(s.implied_format().as_deref(), Some("maven2"));
        assert_eq!(s.effective_direction(), Direction::Desc);
        let s = SearchParams::parse(&p("sort=name")).unwrap();
        assert_eq!(s.effective_direction(), Direction::Asc);
    }

    #[test]
    fn patterns_are_case_insensitive_globs() {
        let m = Pattern::parse("Lib*").unwrap();
        assert!(m.matches("library"));
        assert!(!m.matches("alib"));
        assert!(Pattern::parse("/dir/one.txt")
            .unwrap()
            .matches("/dir/one.txt"));
        assert!(Pattern::parse("*one*").unwrap().matches("/dir/one.txt"));
        assert!(!Pattern::parse("one").unwrap().matches("/dir/one.txt"));
    }

    #[tokio::test]
    async fn versions_texts() {
        let cases = [
            ("name=a", "format is required"),
            ("format=maven2&size=0", "size must be between 1 and 250"),
            ("format=maven2&size=251", "size must be between 1 and 250"),
            ("format=maven2&page=-1", "page must not be negative"),
            (
                "format=maven2&sort=x",
                "sort must be one of [repositories, version, lastUpdated]",
            ),
            (
                "format=maven2&direction=x",
                "\"x\" is not a valid sort direction. Supported values are: ASC, DESC",
            ),
        ];
        for (q, msg) in cases {
            let e = VersionsParams::parse(&p(q)).unwrap_err();
            assert_eq!(
                body(e).await,
                (
                    StatusCode::BAD_REQUEST,
                    format!("ValidationErrorXO{{id='*', message='{msg}'}}")
                ),
                "{q}"
            );
        }
        let v = VersionsParams::parse(&p("format=maven2")).unwrap();
        assert_eq!((v.page, v.size, v.direction), (0, 20, Direction::Desc));
    }

    #[tokio::test]
    async fn repositories_need_format_name_and_version_in_that_order() {
        for (q, missing) in [
            ("name=a&version=1", "format"),
            ("format=maven2&version=1", "name"),
            ("format=maven2&name=a", "version"),
        ] {
            let e = RepositoriesParams::parse(&p(q)).unwrap_err();
            assert_eq!(
                body(e).await.1,
                format!(r#"{{"id":"*","message":"Missing required parameter: {missing}"}}"#)
            );
        }
    }

    #[test]
    fn suggest_limit_must_be_an_integer() {
        assert_eq!(
            SuggestParams::parse(&p("q=a&limit=x"))
                .unwrap_err()
                .status(),
            StatusCode::NOT_FOUND
        );
        let s = SuggestParams::parse(&p("q=AbC&limit=2")).unwrap();
        assert_eq!((s.q.as_deref(), s.limit), (Some("abc"), Some(2)));
    }
}
