//! Release bundle request model and its pure validation (task 2.1,
//! REQ-LIFECYCLE-004 and the tag half of REQ-LIFECYCLE-014).
//!
//! - Names and versions start with a letter, digit or `_`, continue with
//!   letters, digits, `_ . -` (versions also `+`, SemVer build metadata) and
//!   are at most [`MAX_NAME_LEN`] characters.
//! - A tag is at most [`MAX_TAG_LEN`] characters of letters, digits, `_ . -`.
//! - A version containing `+` is addressed as `%2B` in paths
//!   ([`decode_segment`]).
//!
//! Every violation is a `400` in the Artifactory envelope.

use serde::Deserialize;
use serde_json::Value;

use crate::compat::content::policy::ant_match;
use crate::compat::error::ArtifactoryError;

pub const MAX_NAME_LEN: usize = 255;
pub const MAX_TAG_LEN: usize = 128;

/// The body of `POST $RB` (create) as far as validation needs it; the
/// source resolvers read `source` themselves.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct CreateRequest {
    #[serde(default)]
    pub release_bundle_name: Option<String>,
    #[serde(default)]
    pub release_bundle_version: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub source_type: Option<String>,
    #[serde(default)]
    pub source: Option<Value>,
    /// The multi-source form: `[{source_type, <type key>: ...}]`
    /// (REQ-LIFECYCLE-011).
    #[serde(default)]
    pub sources: Option<Value>,
    /// `{included: [{path}], excluded: [{path}]}` over the resolved files
    /// (REQ-LIFECYCLE-012).
    #[serde(default)]
    pub filters: Option<Value>,
    /// Create a mutable draft version (REQ-LIFECYCLE-013).
    #[serde(default)]
    pub draft: Option<bool>,
}

/// The body of `PATCH $RB`: files added to a draft version
/// (REQ-LIFECYCLE-013, 042).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct UpdateRequest {
    #[serde(default)]
    pub release_bundle_name: Option<String>,
    #[serde(default)]
    pub release_bundle_version: Option<String>,
    /// Same shape as `sources[]` of a create.
    #[serde(default)]
    pub add_sources: Option<Value>,
}

/// The path globs of `filters`: a file is bundled when it matches one of
/// `included` (or `included` is empty) and none of `excluded`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Filters {
    pub included: Vec<String>,
    pub excluded: Vec<String>,
}

impl Filters {
    /// Whether the file `path` (inside repository `repo`) survives the
    /// filters. Patterns are Ant globs (`**` spans folders) tried against
    /// the path inside the repository and against `repo/path`.
    pub fn keeps(&self, repo: &str, path: &str) -> bool {
        let full = format!("{repo}/{path}");
        let hit = |p: &String| ant_match(p, path) || ant_match(p, &full);
        (self.included.is_empty() || self.included.iter().any(hit))
            && !self.excluded.iter().any(hit)
    }
}

/// One source of a version: its type and the object its resolver reads
/// (`source` of the single form, the entry itself of `sources[]`).
#[derive(Debug, Clone, PartialEq)]
pub struct SourcePart {
    pub source_type: String,
    pub source: Value,
}

/// A validated create request.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidCreate {
    pub name: String,
    pub version: String,
    pub tag: Option<String>,
    /// The single form's type, or the first `sources[]` entry's.
    pub source_type: String,
    /// What the version records as its sources: the single form's
    /// `source`, or the `sources[]` list.
    pub source: Value,
    /// Every source to resolve, in request order.
    pub parts: Vec<SourcePart>,
    pub filters: Filters,
    /// A mutable draft (`status: DRAFT`, unsigned until finalized).
    pub draft: bool,
}

/// The source types `POST $RB` accepts.
pub const SOURCE_TYPES: [&str; 5] = ["artifacts", "aql", "builds", "packages", "release_bundles"];

fn bad(message: impl Into<String>) -> ArtifactoryError {
    ArtifactoryError::bad_request(message)
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Shared rule of names and versions; `extra` lists the characters allowed
/// after the first one besides letters, digits and `_`.
fn check_identifier(kind: &str, value: &str, extra: &[char]) -> Result<(), ArtifactoryError> {
    if value.is_empty() {
        return Err(bad(format!("Release bundle {kind} is required")));
    }
    if value.chars().count() > MAX_NAME_LEN {
        return Err(bad(format!(
            "Release bundle {kind} must be at most {MAX_NAME_LEN} characters"
        )));
    }
    let mut chars = value.chars();
    let first_ok = chars.next().is_some_and(is_word);
    if !first_ok || !chars.all(|c| is_word(c) || extra.contains(&c)) {
        let allowed = extra.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>();
        return Err(bad(format!(
            "Invalid release bundle {kind} '{value}': it must start with a letter, digit or '_' \
             and contain only letters, digits, '_', {}",
            allowed.join(", ")
        )));
    }
    Ok(())
}

pub fn validate_name(name: &str) -> Result<(), ArtifactoryError> {
    check_identifier("name", name, &['.', '-'])
}

pub fn validate_version(version: &str) -> Result<(), ArtifactoryError> {
    check_identifier("version", version, &['.', '-', '+'])
}

pub fn validate_tag(tag: &str) -> Result<(), ArtifactoryError> {
    if tag.chars().count() > MAX_TAG_LEN {
        return Err(bad(format!(
            "Release bundle tag must be at most {MAX_TAG_LEN} characters"
        )));
    }
    if !tag.chars().all(|c| is_word(c) || c == '.' || c == '-') {
        return Err(bad(format!(
            "Invalid release bundle tag '{tag}': use letters, digits, '_', '.' and '-'"
        )));
    }
    Ok(())
}

/// Percent-decode one path segment (`2.0.0%2Bbuild.7` → `2.0.0+build.7`).
/// A literal `+` stays a `+` (path, not form, encoding). Undecodable input is
/// returned unchanged.
pub fn decode_segment(raw: &str) -> String {
    urlencoding::decode(raw)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| raw.to_string())
}

/// Parse and validate a create body.
pub fn parse_create(body: &[u8]) -> Result<ValidCreate, ArtifactoryError> {
    let req: CreateRequest = serde_json::from_slice(body)
        .map_err(|e| bad(format!("Invalid release bundle request: {e}")))?;
    validate_create(req)
}

pub fn validate_create(req: CreateRequest) -> Result<ValidCreate, ArtifactoryError> {
    let name = req.release_bundle_name.unwrap_or_default();
    let version = req.release_bundle_version.unwrap_or_default();
    validate_name(&name)?;
    validate_version(&version)?;
    let tag = req.tag.filter(|t| !t.is_empty());
    if let Some(t) = &tag {
        validate_tag(t)?;
    }
    let (source_type, source, parts) = match req.source_type {
        Some(t) => {
            let part = source_part(&t, req.source.unwrap_or(Value::Null))?;
            (t, part.source.clone(), vec![part])
        }
        None => multi_sources(req.sources.unwrap_or(Value::Null))?,
    };
    let filters = parse_filters(req.filters.unwrap_or(Value::Null))?;
    Ok(ValidCreate {
        name,
        version,
        tag,
        source_type,
        source,
        parts,
        filters,
        draft: req.draft.unwrap_or(false),
    })
}

/// Parse and validate a `PATCH $RB` body into the files to add, as a create
/// of the same version from `add_sources`; without `add_sources` it is `400`.
pub fn parse_update(body: &[u8]) -> Result<ValidCreate, ArtifactoryError> {
    let req: UpdateRequest = serde_json::from_slice(body)
        .map_err(|e| bad(format!("Invalid release bundle update: {e}")))?;
    let name = req.release_bundle_name.unwrap_or_default();
    let version = req.release_bundle_version.unwrap_or_default();
    validate_name(&name)?;
    validate_version(&version)?;
    let list = req
        .add_sources
        .filter(|l| l.as_array().is_some_and(|a| !a.is_empty()))
        .ok_or_else(|| bad("add_sources must list at least one source"))?;
    let (source_type, source, parts) = multi_sources(list)?;
    Ok(ValidCreate {
        name,
        version,
        tag: None,
        source_type,
        source,
        parts,
        filters: Filters::default(),
        draft: true,
    })
}

/// `filters` of a create body: absent or `null` means none; otherwise an
/// object whose `included`/`excluded` lists hold `{"path": glob}` entries
/// (a bare glob string is tolerated).
pub fn parse_filters(raw: Value) -> Result<Filters, ArtifactoryError> {
    if raw.is_null() {
        return Ok(Filters::default());
    }
    let obj = raw
        .as_object()
        .ok_or_else(|| bad("filters must be an object"))?;
    let list = |key: &str| -> Result<Vec<String>, ArtifactoryError> {
        let entries = match obj.get(key) {
            None | Some(Value::Null) => return Ok(Vec::new()),
            Some(Value::Array(a)) => a,
            Some(_) => return Err(bad(format!("filters.{key} must be a list"))),
        };
        entries
            .iter()
            .map(|e| {
                e.as_str()
                    .or_else(|| e.get("path").and_then(Value::as_str))
                    .filter(|p| !p.trim().is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| bad(format!("Every filters.{key} entry needs a path")))
            })
            .collect()
    };
    Ok(Filters {
        included: list("included")?,
        excluded: list("excluded")?,
    })
}

fn check_source_type(source_type: &str) -> Result<(), ArtifactoryError> {
    if SOURCE_TYPES.contains(&source_type) {
        Ok(())
    } else {
        Err(bad(format!(
            "Invalid source_type '{source_type}': must be one of {}",
            SOURCE_TYPES.join(", ")
        )))
    }
}

/// The single form `source_type` + `source`.
fn source_part(source_type: &str, source: Value) -> Result<SourcePart, ArtifactoryError> {
    check_source_type(source_type)?;
    if !source.is_object() {
        return Err(bad("source is required and must be an object"));
    }
    Ok(SourcePart {
        source_type: source_type.to_string(),
        source,
    })
}

/// The multi-source form: every entry names a valid `source_type` and
/// carries its type key itself (or, tolerated, under `source`).
fn multi_sources(list: Value) -> Result<(String, Value, Vec<SourcePart>), ArtifactoryError> {
    let entries = list
        .as_array()
        .filter(|l| !l.is_empty())
        .ok_or_else(|| bad("source_type and source, or a non-empty sources list, are required"))?;
    let mut parts = Vec::with_capacity(entries.len());
    for entry in entries {
        let t = entry
            .get("source_type")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("Every sources entry needs a source_type"))?;
        let body = match entry.get("source") {
            Some(inner) if inner.is_object() => inner.clone(),
            _ => entry.clone(),
        };
        parts.push(source_part(t, body)?);
    }
    Ok((parts[0].source_type.clone(), list, parts))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use serde_json::json;

    fn status(r: Result<(), ArtifactoryError>) -> Option<StatusCode> {
        r.err().map(|e| e.status)
    }

    #[test]
    fn update_needs_add_sources_and_marks_a_draft() {
        let ok = json!({"release_bundle_name": "rb", "release_bundle_version": "1",
            "add_sources": [{"source_type": "artifacts", "artifacts": [{"path": "r/a"}]}]});
        let u = parse_update(ok.to_string().as_bytes()).unwrap();
        assert!(u.draft);
        assert_eq!(u.parts.len(), 1);
        assert_eq!(u.parts[0].source_type, "artifacts");
        for bad in [
            json!({"release_bundle_name": "rb", "release_bundle_version": "1"}),
            json!({"release_bundle_name": "rb", "release_bundle_version": "1", "add_sources": []}),
            json!({"release_bundle_version": "1", "add_sources": [{"source_type": "aql"}]}),
            json!({"release_bundle_name": "rb", "release_bundle_version": "1",
                "add_sources": [{"source_type": "nope"}]}),
        ] {
            let e = parse_update(bad.to_string().as_bytes()).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad}");
        }
        assert!(parse_update(b"not json").is_err());
        let d = parse_create(br#"{"release_bundle_name":"rb","release_bundle_version":"1","draft":true,"source_type":"artifacts","source":{"artifacts":[{"path":"r/a"}]}}"#).unwrap();
        assert!(d.draft);
    }

    #[test]
    fn names_start_with_a_word_character() {
        for ok in ["a", "_x", "9lives", "my-bundle.v2", "A_b-c.d"] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "-bad", ".x", "bad name", "a+b", "a/b", "é"] {
            assert_eq!(
                status(validate_name(bad)),
                Some(StatusCode::BAD_REQUEST),
                "{bad}"
            );
        }
    }

    #[test]
    fn versions_also_allow_plus() {
        for ok in ["1", "1.0.0", "2.0.0+build.7", "1.0.0-rc.1", "_v"] {
            assert!(validate_version(ok).is_ok(), "{ok}");
        }
        for bad in ["", "bad version!", "+1", "1 0", "1/0"] {
            assert!(validate_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn length_limit_is_255() {
        assert!(validate_name(&"n".repeat(255)).is_ok());
        assert!(validate_name(&"n".repeat(256)).is_err());
        assert!(validate_version(&"1".repeat(256)).is_err());
    }

    #[test]
    fn tags() {
        assert!(validate_tag("release-1.0_x").is_ok());
        assert!(validate_tag(&"t".repeat(128)).is_ok());
        assert!(validate_tag(&"t".repeat(129)).is_err());
        assert!(validate_tag("has space").is_err());
        assert!(validate_tag("a+b").is_err());
    }

    #[test]
    fn decodes_percent_2b() {
        assert_eq!(decode_segment("2.0.0%2Bbuild.7"), "2.0.0+build.7");
        assert_eq!(decode_segment("2.0.0%2bbuild.7"), "2.0.0+build.7");
        assert_eq!(decode_segment("1+2"), "1+2");
        assert_eq!(decode_segment("%FF"), "%FF");
    }

    #[test]
    fn parse_create_accepts_a_valid_body() {
        let body = json!({
            "release_bundle_name": "rb",
            "release_bundle_version": "2.0.0+b",
            "tag": "t1",
            "source_type": "artifacts",
            "source": {"artifacts": [{"path": "r/a.txt"}]}
        });
        let v = parse_create(body.to_string().as_bytes()).unwrap();
        assert_eq!(v.name, "rb");
        assert_eq!(v.version, "2.0.0+b");
        assert_eq!(v.tag.as_deref(), Some("t1"));
        assert_eq!(v.source_type, "artifacts");
        assert!(v.source["artifacts"].is_array());
    }

    #[test]
    fn parse_create_refuses_bad_bodies() {
        let base = json!({
            "release_bundle_name": "rb",
            "release_bundle_version": "1",
            "source_type": "artifacts",
            "source": {}
        });
        let with = |k: &str, v: Value| {
            let mut b = base.clone();
            b[k] = v;
            parse_create(b.to_string().as_bytes()).map(|_| ())
        };
        assert!(parse_create(base.to_string().as_bytes()).is_ok());
        assert!(parse_create(b"not json").is_err());
        assert!(with("release_bundle_name", json!("-bad name")).is_err());
        assert!(with("release_bundle_version", json!("bad version!")).is_err());
        assert!(with("tag", json!("bad tag")).is_err());
        assert!(with("source_type", json!("nope")).is_err());
        assert!(with("source", json!(null)).is_err());
        let mut no_type = base.clone();
        no_type.as_object_mut().unwrap().remove("source_type");
        assert!(parse_create(no_type.to_string().as_bytes()).is_err());
        // an empty tag means no tag
        assert!(with("tag", json!("")).is_ok());
        let e = parse_create(b"{}").unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert_eq!(e.body()["errors"][0]["status"], 400);
    }

    #[test]
    fn single_source_is_one_part() {
        let body = json!({
            "release_bundle_name": "rb", "release_bundle_version": "1",
            "source_type": "aql", "source": {"aql": "items.find()"}
        });
        let v = parse_create(body.to_string().as_bytes()).unwrap();
        assert_eq!(v.parts.len(), 1);
        assert_eq!(v.parts[0].source_type, "aql");
        assert_eq!(v.parts[0].source, v.source);
    }

    #[test]
    fn sources_list_holds_several_parts() {
        let body = json!({
            "release_bundle_name": "rb", "release_bundle_version": "1",
            "sources": [
                {"source_type": "release_bundles",
                 "release_bundles": [{"release_bundle_name": "a", "release_bundle_version": "1"}]},
                {"source_type": "artifacts", "source": {"artifacts": [{"path": "r/b"}]}}
            ]
        });
        let v = parse_create(body.to_string().as_bytes()).unwrap();
        assert_eq!(v.source_type, "release_bundles");
        assert!(v.source.is_array());
        assert_eq!(v.parts.len(), 2);
        assert!(v.parts[0].source["release_bundles"].is_array());
        assert_eq!(v.parts[1].source_type, "artifacts");
        assert!(v.parts[1].source["artifacts"].is_array());
    }

    #[test]
    fn sources_list_is_validated() {
        let base = json!({"release_bundle_name": "rb", "release_bundle_version": "1"});
        for bad in [
            json!([]),
            json!({}),
            json!([{"artifacts": []}]),
            json!([{"source_type": "nope"}]),
            json!(["x"]),
        ] {
            let mut b = base.clone();
            b["sources"] = bad.clone();
            let e = parse_create(b.to_string().as_bytes()).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[test]
    fn filters_parse_paths_and_reject_bad_shapes() {
        assert_eq!(parse_filters(Value::Null).unwrap(), Filters::default());
        let f = parse_filters(json!({"excluded": [{"path": "**/*.png"}], "included": ["a/**"]}))
            .unwrap();
        assert_eq!(f.excluded, vec!["**/*.png"]);
        assert_eq!(f.included, vec!["a/**"]);
        assert!(parse_filters(json!("x")).is_err());
        assert!(parse_filters(json!({"excluded": {"path": "x"}})).is_err());
        assert!(parse_filters(json!({"excluded": [{"sha": "x"}]})).is_err());
        assert!(parse_filters(json!({"included": [""]})).is_err());
    }

    #[test]
    fn filters_keep_by_glob() {
        let none = Filters::default();
        assert!(none.keeps("r", "a/x.png"));
        let ex = Filters {
            excluded: vec!["**/*.png".into()],
            ..Filters::default()
        };
        assert!(ex.keeps("r", "a/keep.txt"));
        assert!(!ex.keeps("r", "a/drop.png"));
        assert!(!ex.keeps("r", "drop.png"));
        let all = Filters {
            excluded: vec!["**".into()],
            ..Filters::default()
        };
        assert!(!all.keeps("r", "a/keep.txt"));
        let inc = Filters {
            included: vec!["r/a/**".into()],
            excluded: vec!["**/*.tmp".into()],
        };
        assert!(inc.keeps("r", "a/b/c.txt"));
        assert!(!inc.keeps("r", "b/c.txt"));
        assert!(!inc.keeps("r", "a/c.tmp"));
    }

    #[test]
    fn create_carries_filters() {
        let v = parse_create(
            br#"{"release_bundle_name":"n","release_bundle_version":"1","source_type":"artifacts",
                "source":{"artifacts":[]},"filters":{"excluded":[{"path":"**"}]}}"#,
        )
        .unwrap();
        assert_eq!(v.filters.excluded, vec!["**"]);
        assert!(parse_create(
            br#"{"release_bundle_name":"n","release_bundle_version":"1","source_type":"artifacts",
                "source":{"artifacts":[]},"filters":7}"#,
        )
        .is_err());
    }
}
