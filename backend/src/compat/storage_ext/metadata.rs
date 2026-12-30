//! Item properties beyond the MVP's `?properties` (plan 3.6+): download
//! matrix parameters (REQ-AF-STORAGE-010), the `PATCH api/metadata` update
//! (REQ-AF-STORAGE-011), property reads through a virtual repository
//! (REQ-AF-STORAGE-012) and the key length limit (REQ-AF-STORAGE-013).

use std::collections::BTreeMap;

use axum::{
    body::Bytes,
    extract::{OriginalUri, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::patch,
    Router,
};
use serde_json::Value;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::events::property as events;

use super::super::auth::CompatUser;
use super::super::content::deploy::Properties;
use super::super::error::ArtifactoryError;
use super::super::storage::{self, Target};
use super::flag_param;

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

const METADATA_PREFIX: &str = "/artifactory/api/metadata/";

/// Longest property key the store accepts (the original's column width).
pub const MAX_KEY_LEN: usize = 255;

/// The metadata route, mounted next to the storage API. `DELETE` is
/// registered but not served (an admin gets `501`), and a plain `OPTIONS`
/// answers `200` with `Allow: PATCH,DELETE` (REQ-ACCESS-102).
pub fn routes() -> Router<SharedState> {
    crate::compat::platform::options::with_allow(Router::new().route(
        "/artifactory/api/metadata/{*rest}",
        patch(handle_patch).delete(crate::compat::platform::ui::writes::refuse_af),
    ))
}

/// Refuses keys longer than [`MAX_KEY_LEN`] characters (REQ-AF-STORAGE-013).
pub fn validate_keys(props: &Properties) -> ApiResult<()> {
    match props.iter().find(|(k, _)| k.chars().count() > MAX_KEY_LEN) {
        Some((k, _)) => Err(ArtifactoryError::bad_request(format!(
            "Property key '{}...' is longer than {MAX_KEY_LEN} characters",
            k.chars().take(32).collect::<String>()
        ))),
        None => Ok(()),
    }
}

/// Whether a PATCH body's media type is plain JSON (`application/json`,
/// parameters allowed). An absent `Content-Type` is taken as JSON.
pub fn is_json(headers: &HeaderMap) -> bool {
    let Some(ct) = headers.get(header::CONTENT_TYPE) else {
        return true;
    };
    let essence = ct
        .to_str()
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    essence == "application/json"
}

/// A parsed `{"props":{...}}` body: keys to set and keys to remove (`null`).
#[derive(Debug, Default, PartialEq)]
pub struct Patch {
    pub set: Properties,
    pub remove: Vec<String>,
}

/// Parses the PATCH body. A value is a string, a scalar (rendered as text),
/// an array of those (multi-value) or `null` (remove the key).
pub fn parse_patch(body: &[u8]) -> ApiResult<Patch> {
    let bad = |m: String| ArtifactoryError::bad_request(m);
    let value: Value =
        serde_json::from_slice(body).map_err(|e| bad(format!("Unable to parse JSON body: {e}")))?;
    let props = value
        .get("props")
        .and_then(Value::as_object)
        .ok_or_else(|| bad("Expected a 'props' object".into()))?;
    let mut out = Patch::default();
    for (k, v) in props {
        let key = k.trim().to_string();
        if key.is_empty() {
            return Err(bad("Property keys may not be empty".into()));
        }
        let values = match v {
            Value::Null => {
                out.remove.push(key);
                continue;
            }
            Value::Array(items) => items.iter().map(text).collect::<ApiResult<Vec<_>>>()?,
            other => vec![text(other)?],
        };
        let mut unique: Vec<String> = Vec::new();
        for v in values {
            if !unique.contains(&v) {
                unique.push(v);
            }
        }
        out.set.push((key, unique));
    }
    Ok(out)
}

fn text(v: &Value) -> ApiResult<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(ArtifactoryError::bad_request(
            "Property values must be strings, numbers, booleans or arrays of them",
        )),
    }
}

async fn handle_patch(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match apply_patch(&state, &user, &uri, &headers, &body).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

async fn apply_patch(
    state: &SharedState,
    user: &AuthExtension,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    body: &[u8],
) -> ApiResult<()> {
    if !is_json(headers) {
        return Err(ArtifactoryError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unsupported media type: the metadata API accepts application/json",
        ));
    }
    let rest = uri.path().strip_prefix(METADATA_PREFIX).unwrap_or_default();
    let (key, path) = storage::split_target(rest)
        .ok_or_else(|| ArtifactoryError::bad_request("Invalid metadata path"))?;
    let query = storage::parse_query(uri.query());
    let target = storage::resolve(state, user, &key).await?;
    if target.virtual_repo {
        return Err(virtual_write(&key));
    }
    let patch = parse_patch(body)?;
    validate_keys(&patch.set)?;
    storage::require_annotate(state, user, &target).await?;
    let node = storage::find_node(state, &target, &path)
        .await?
        .ok_or_else(|| storage::missing(&key, &path))?;
    let recursive = flag_param(&query, "recursive");
    let paths = storage::affected_paths(state, &target, &path, &node, recursive).await?;
    // `artifact_property` events, as for `PUT`/`DELETE ?properties`
    // (REQ-INTEGRATIONS-009, REQ-TF-120).
    let base = format!(
        "{}/artifactory",
        crate::api::extractors::request_base_url_from_request(headers, Some(uri))
            .trim_end_matches('/')
    );
    if !patch.remove.is_empty() {
        let removed =
            storage::delete_properties(state, target.repo_id, &paths, &patch.remove).await?;
        events::changed(state, user, &base, &key, "deleted", removed).await;
    }
    if !patch.set.is_empty() {
        storage::set_properties(state, target.repo_id, &paths, &patch.set).await?;
        let changes = events::set_changes(&paths, &patch.set);
        events::changed(state, user, &base, &key, "added", changes).await;
    }
    Ok(())
}

fn virtual_write(key: &str) -> ArtifactoryError {
    ArtifactoryError::not_found(format!(
        "Properties cannot be changed through virtual repository '{key}'"
    ))
}

/// A storage-API request on a virtual repository: property writes are
/// refused with `404`; a read is served from the first member (by priority)
/// the caller may read that holds `path`.
pub(in crate::compat) async fn virtual_read(
    state: &SharedState,
    user: &AuthExtension,
    target: &Target,
    method: &Method,
    path: &str,
) -> ApiResult<Target> {
    if *method != Method::GET {
        return Err(virtual_write(&target.key));
    }
    let members: Vec<String> = arsenal_store::query_scalar(
        "SELECT r.key FROM virtual_repo_members m          JOIN repositories r ON r.id = m.member_repo_id          WHERE m.virtual_repo_id = $1 AND ($2 = '' OR EXISTS (              SELECT 1 FROM artifacts a WHERE a.repository_id = r.id AND a.is_deleted = false              AND (a.path = $2 OR starts_with(a.path, $2 || '/'))))          ORDER BY m.priority, r.key",
    )
    .bind(target.repo_id)
    .bind(path)
    .fetch_all(&state.db)
    .await
    .map_err(storage::db_err)?;
    for member in members {
        if let Ok(t) = storage::resolve(state, user, &member).await {
            if !t.virtual_repo {
                return Ok(t);
            }
        }
    }
    Err(storage::missing(&target.key, path))
}

/// Whether the stored properties satisfy the download matrix parameters.
/// `k=v` is non-conflicting: it holds when the item has no `k` or one of
/// `k`'s values is among `v`. `k+=v` (key `k+` after the matrix split) is
/// mandatory: the item must carry `k` with one of the values in `v`.
pub fn matrix_ok(stored: &BTreeMap<String, Vec<String>>, params: &[(String, Vec<String>)]) -> bool {
    params.iter().all(|(key, wanted)| {
        let (key, mandatory) = match key.strip_suffix('+') {
            Some(k) => (k, true),
            None => (key.as_str(), false),
        };
        match stored.get(key) {
            None => !mandatory,
            Some(have) => wanted.iter().any(|w| have.contains(w)),
        }
    })
}

/// The refusal of a download whose matrix parameters do not match.
pub fn mismatch() -> Response {
    ArtifactoryError::new(
        StatusCode::NOT_FOUND,
        "Unable to find item: mandatory properties do not match".to_string(),
    )
    .into_response()
}

/// GET/HEAD on `<key>/<path>` with matrix parameters: `Some(404)` when the
/// item's properties do not satisfy them, `None` to serve the download.
pub async fn check_download(
    state: &SharedState,
    key: &str,
    path: &str,
    params: &[(String, Vec<String>)],
) -> Option<Response> {
    if params.is_empty() {
        return None;
    }
    let rows: Vec<(String, String)> = arsenal_store::query_as(
        "SELECT p.key, p.value FROM compat_properties p \
         JOIN repositories r ON r.id = p.repository_id \
         WHERE r.key = $1 AND p.path = $2",
    )
    .bind(key)
    .bind(path.trim_matches('/'))
    .fetch_all(&state.db)
    .await
    .ok()?;
    let mut stored: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (k, v) in rows {
        stored.entry(k).or_default().push(v);
    }
    (!matrix_ok(&stored, params)).then(mismatch)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn options_on_metadata_answers_patch_and_delete() {
        use tower::ServiceExt;
        let app = routes().with_state(crate::compat::tests::test_state());
        let res = app
            .oneshot(
                axum::http::Request::builder()
                    .method("OPTIONS")
                    .uri("/artifactory/api/metadata/a/b.txt")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::ALLOW], "PATCH,DELETE");
    }

    fn p(k: &str, v: &[&str]) -> (String, Vec<String>) {
        (k.to_string(), v.iter().map(|s| s.to_string()).collect())
    }

    fn stored() -> BTreeMap<String, Vec<String>> {
        BTreeMap::from([("color".to_string(), vec!["red".to_string()])])
    }

    #[test]
    fn non_conflicting_params() {
        let s = stored();
        assert!(matrix_ok(&s, &[p("color", &["red"])]));
        assert!(matrix_ok(&s, &[p("nokey", &["x"])]));
        assert!(!matrix_ok(&s, &[p("color", &["blue"])]));
        assert!(matrix_ok(&s, &[p("color", &["blue", "red"])]));
        assert!(matrix_ok(&s, &[]));
    }

    #[test]
    fn mandatory_params() {
        let s = stored();
        assert!(matrix_ok(&s, &[p("color+", &["red"])]));
        assert!(!matrix_ok(&s, &[p("nokey+", &["x"])]));
        assert!(!matrix_ok(&s, &[p("color+", &["blue"])]));
        assert!(!matrix_ok(&s, &[p("color", &["red"]), p("nokey+", &["x"])]));
    }

    #[test]
    fn keys_up_to_255_chars_pass() {
        let ok: Properties = vec![("k".repeat(255), vec!["v".into()])];
        assert!(validate_keys(&ok).is_ok());
        let long: Properties = vec![("a".into(), vec![]), ("k".repeat(256), vec!["v".into()])];
        assert!(validate_keys(&long).is_err());
    }

    #[test]
    fn only_plain_json_is_accepted() {
        let mut h = HeaderMap::new();
        assert!(is_json(&h));
        h.insert(
            header::CONTENT_TYPE,
            "application/json; charset=utf-8".parse().unwrap(),
        );
        assert!(is_json(&h));
        h.insert(
            header::CONTENT_TYPE,
            "application/merge-patch+json".parse().unwrap(),
        );
        assert!(!is_json(&h));
    }

    #[test]
    fn patch_body_sets_and_removes() {
        let p = parse_patch(br#"{"props":{"gone":null,"shape":"round","n":[1,"1","b"]}}"#).unwrap();
        assert_eq!(p.remove, vec!["gone".to_string()]);
        assert!(p.set.contains(&("shape".into(), vec!["round".into()])));
        assert!(p.set.contains(&("n".into(), vec!["1".into(), "b".into()])));
        assert!(parse_patch(b"{}").is_err());
        assert!(parse_patch(b"nope").is_err());
        assert!(parse_patch(br#"{"props":{"k":{"x":1}}}"#).is_err());
        assert!(parse_patch(br#"{"props":{" ":"v"}}"#).is_err());
    }

    #[test]
    fn mismatch_is_a_404_naming_properties() {
        assert_eq!(mismatch().status(), StatusCode::NOT_FOUND);
    }
}
