//! `GET api/versions/<repo|_any>/<path|_any>[?listFiles=1][&<prop>=<v>]`
//! (REQ-AF-SEARCH-034): the highest `version` property value (Maven
//! ordering) among the readable files under the path that carry the extra
//! properties, with the files of that version on request.

use axum::{
    extract::{Query, State},
    http::{HeaderMap, Uri},
    response::Response,
    Extension,
};
use serde_json::json;

use crate::api::SharedState;
use crate::formats::maven_version::latest_version;

use super::super::auth::{CompatAuthState, CompatUser};
use super::super::error::ArtifactoryError;
use super::super::items::ItemFilter;
use super::rest::props_match;
use super::{sorted, ApiResult, Ctx};

const ANY: &str = "_any";
const VERSION_KEY: &str = "version";

/// `(repos, path prefix)` of `<repo|_any>/<path|_any>`.
pub fn target(rest: &str) -> (Vec<String>, Option<String>) {
    let rest = rest.trim_matches('/');
    let (repo, path) = rest.split_once('/').unwrap_or((rest, ANY));
    let repo = urlencoding::decode(repo)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| repo.to_string());
    let repos = if repo == ANY || repo.is_empty() {
        Vec::new()
    } else {
        vec![repo]
    };
    // Each segment is percent-decoded like the repository key (minor
    // finding of the wave-core review).
    let path = path
        .trim_matches('/')
        .split('/')
        .map(|seg| {
            urlencoding::decode(seg)
                .map(|s| s.into_owned())
                .unwrap_or_else(|_| seg.to_string())
        })
        .collect::<Vec<_>>()
        .join("/");
    let prefix = (path != ANY && !path.is_empty()).then(|| format!("{path}/"));
    (repos, prefix)
}

/// The property criteria of the query (everything but `listFiles`).
pub fn extra_props(q: &[(String, String)]) -> Vec<(String, Vec<String>)> {
    q.iter()
        .filter(|(k, _)| k != "listFiles" && !k.is_empty())
        .map(|(k, v)| (k.clone(), super::list(Some(v))))
        .collect()
}

fn list_files(q: &[(String, String)]) -> bool {
    super::param(q, "listFiles").is_some_and(|v| matches!(v.trim(), "1" | "true"))
}

pub async fn latest(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Query<Vec<(String, String)>>,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let rest = uri
        .path()
        .strip_prefix("/artifactory/api/versions/")
        .unwrap_or_default()
        .to_string();
    let (repos, prefix) = target(&rest);
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let filter = ItemFilter {
        path_prefix: prefix,
        ..Default::default()
    };
    let crit = extra_props(&q);
    let items: Vec<_> = sorted(ctx.items(&repos, &filter, false).await?)
        .into_iter()
        .filter(|i| props_match(&i.item.properties, &crit))
        .filter(|i| i.item.properties.iter().any(|(k, _)| k == VERSION_KEY))
        .collect();
    let versions: Vec<String> = items
        .iter()
        .flat_map(|i| {
            i.item
                .properties
                .iter()
                .filter(|(k, _)| k == VERSION_KEY)
                .map(|(_, v)| v.clone())
        })
        .collect();
    let Some(version) = latest_version(&versions).cloned() else {
        return Err(ArtifactoryError::not_found(
            "Unable to find artifact versions",
        ));
    };
    let artifacts: Vec<_> = if list_files(&q) {
        items
            .iter()
            .filter(|i| {
                i.item
                    .properties
                    .iter()
                    .any(|(k, v)| k == VERSION_KEY && *v == version)
            })
            .map(|i| json!({"uri": ctx.storage_uri(&i.item)}))
            .collect()
    } else {
        Vec::new()
    };
    Ok(super::json_response(
        json!({"version": version, "artifacts": artifacts}),
    ))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_reads_any_and_paths() {
        assert_eq!(target("_any/_any"), (vec![], None));
        assert_eq!(target("r/_any"), (vec!["r".to_string()], None));
        assert_eq!(
            target("r/tool/x"),
            (vec!["r".to_string()], Some("tool/x/".to_string()))
        );
        assert_eq!(target("r"), (vec!["r".to_string()], None));
    }

    #[test]
    fn extra_props_skip_list_files() {
        let q = vec![
            ("listFiles".to_string(), "1".to_string()),
            ("os".to_string(), "linux".to_string()),
        ];
        assert_eq!(
            extra_props(&q),
            vec![("os".to_string(), vec!["linux".to_string()])]
        );
        assert!(list_files(&q));
        assert!(!list_files(&[]));
    }
}
