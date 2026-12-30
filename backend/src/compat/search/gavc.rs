//! Maven coordinate searches (REQ-AF-SEARCH-025, 026): `api/search/gavc`,
//! `api/search/versions` and `api/search/latestVersion`, over the files of
//! the readable Maven-layout repositories.

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, Uri},
    response::{IntoResponse, Response},
    Extension,
};
use serde_json::json;
use uuid::Uuid;

use crate::api::SharedState;
use crate::formats::maven_version::sort_maven_versions;

use super::super::auth::{CompatAuthState, CompatUser};
use super::super::error::ArtifactoryError;
use super::super::items::{full_path, ItemFilter, LoadedItem};
use super::{param, repos_param, result_row, results, sorted, ApiResult, Ctx, Detail, NO_RESULTS};

type Params = Query<Vec<(String, String)>>;

/// Repository formats laid out as `maven-2-default`.
const MAVEN_FORMATS: [&str; 3] = ["maven", "gradle", "sbt"];

/// The Maven coordinates of a file stored under the `maven-2-default` layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gavc {
    pub group: String,
    pub artifact: String,
    pub version: String,
    pub classifier: Option<String>,
}

/// Skip a unique-snapshot timestamp (`20240101.120000-3`) at the start of
/// `s`, answering what follows it.
fn after_timestamp(s: &str) -> Option<&str> {
    let (stamp, rest) = s.split_at(s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?);
    let rest = rest.strip_prefix('-')?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    (stamp.contains('.') && digits > 0).then(|| &rest[digits..])
}

/// `<group path>/<artifact>/<version>/<artifact>-<version>[-<classifier>].<ext>`.
pub fn parse(path: &str) -> Option<Gavc> {
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    let n = seg.len();
    if n < 4 {
        return None;
    }
    let (name, version, artifact) = (seg[n - 1], seg[n - 2], seg[n - 3]);
    let rest = match name.strip_prefix(&format!("{artifact}-{version}")) {
        Some(rest) => rest,
        None => {
            let base = version.strip_suffix("-SNAPSHOT")?;
            after_timestamp(name.strip_prefix(&format!("{artifact}-{base}-"))?)?
        }
    };
    let classifier = match rest.strip_prefix('-') {
        Some(c) => Some(c.split('.').next().filter(|c| !c.is_empty())?.to_string()),
        None if rest.starts_with('.') => None,
        None => return None,
    };
    Some(Gavc {
        group: seg[..n - 3].join("."),
        artifact: artifact.to_string(),
        version: version.to_string(),
        classifier,
    })
}

/// The coordinates a search asks for; any subset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    pub g: Option<String>,
    pub a: Option<String>,
    pub v: Option<String>,
    pub c: Option<String>,
}

impl Wanted {
    pub fn of(q: &[(String, String)]) -> Self {
        let get = |n: &str| {
            param(q, n)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Wanted {
            g: get("g"),
            a: get("a"),
            v: get("v"),
            c: get("c"),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.g.is_none() && self.a.is_none() && self.v.is_none() && self.c.is_none()
    }

    pub fn matches(&self, c: &Gavc) -> bool {
        let eq = |want: &Option<String>, have: Option<&str>| {
            want.as_deref()
                .is_none_or(|w| have.is_some_and(|h| super::super::aql::parser::wildcard(w, h)))
        };
        eq(&self.g, Some(&c.group))
            && eq(&self.a, Some(&c.artifact))
            && eq(&self.v, Some(&c.version))
            && eq(&self.c, c.classifier.as_deref())
    }

    /// The group as a path prefix, when given literally.
    fn path_prefix(&self) -> Option<String> {
        self.g
            .as_deref()
            .filter(|g| !g.contains(['*', '?']))
            .map(|g| format!("{}/", g.replace('.', "/")))
    }
}

/// The readable files of Maven-layout repositories matching `wanted`.
async fn matching(
    ctx: &Ctx<'_>,
    q: &[(String, String)],
    wanted: &Wanted,
) -> ApiResult<Vec<(LoadedItem, Gavc)>> {
    let filter = ItemFilter {
        path_prefix: wanted.path_prefix(),
        ..Default::default()
    };
    let items = ctx.items(&repos_param(q), &filter, false).await?;
    let ids: Vec<Uuid> = items.iter().map(|i| i.repo_id).collect();
    let maven: std::collections::HashSet<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM repositories WHERE id = ANY($1) AND format::text = ANY($2)",
    )
    .bind(&ids)
    .bind(MAVEN_FORMATS.map(str::to_string).to_vec())
    .fetch_all(&ctx.state.db)
    .await
    .map_err(super::super::aql::db_err)?
    .into_iter()
    .collect();
    Ok(sorted(items)
        .into_iter()
        .filter(|i| maven.contains(&i.repo_id))
        .filter_map(|i| {
            let c = parse(&full_path(&i.item))?;
            wanted.matches(&c).then_some((i, c))
        })
        .collect())
}

fn require_coordinates(wanted: &Wanted) -> ApiResult<()> {
    if wanted.is_empty() {
        return Err(ArtifactoryError::bad_request(
            "Missing groupId, artifactId, version or classifier",
        ));
    }
    Ok(())
}

/// `GET api/search/gavc?g=&a=&v=&c=` (REQ-AF-SEARCH-025).
pub async fn gavc(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let wanted = Wanted::of(&q);
    require_coordinates(&wanted)?;
    let ctx = Ctx::new(&state, &auth, &user, &headers, &uri);
    let detail = Detail::of(&headers);
    let found = matching(&ctx, &q, &wanted).await?;
    Ok(results(
        found
            .iter()
            .map(|(i, _)| result_row(&ctx, i, detail))
            .collect(),
    ))
}

/// The distinct versions of the matches, newest first (Maven ordering).
pub fn newest_first(found: &[Gavc]) -> Vec<String> {
    let mut versions: Vec<String> = found.iter().map(|c| c.version.clone()).collect();
    versions.sort();
    versions.dedup();
    let mut ordered = sort_maven_versions(&versions);
    ordered.reverse();
    ordered
}

async fn versions_of(
    state: &SharedState,
    auth: &CompatAuthState,
    user: &crate::api::middleware::auth::AuthExtension,
    q: &[(String, String)],
    uri: &Uri,
    headers: &HeaderMap,
) -> ApiResult<Vec<String>> {
    let wanted = Wanted::of(q);
    require_coordinates(&wanted)?;
    let ctx = Ctx::new(state, auth, user, headers, uri);
    let found: Vec<Gavc> = matching(&ctx, q, &wanted)
        .await?
        .into_iter()
        .map(|(_, c)| c)
        .collect();
    let versions = newest_first(&found);
    if versions.is_empty() {
        return Err(ArtifactoryError::not_found(NO_RESULTS));
    }
    Ok(versions)
}

/// `GET api/search/versions?g=&a=` (REQ-AF-SEARCH-026).
pub async fn versions(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let versions = versions_of(&state, &auth, &user, &q, &uri, &headers).await?;
    Ok(super::json_response(json!({
        "results": versions
            .iter()
            .map(|v| json!({"version": v, "integration": is_integration(v)}))
            .collect::<Vec<_>>(),
    })))
}

/// A snapshot (integration) version.
pub fn is_integration(version: &str) -> bool {
    version.ends_with("-SNAPSHOT")
}

/// `GET api/search/latestVersion?g=&a=` (REQ-AF-SEARCH-026): plain text.
pub async fn latest_version(
    State(state): State<SharedState>,
    Extension(auth): Extension<CompatAuthState>,
    CompatUser(user): CompatUser,
    Query(q): Params,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let versions = match versions_of(&state, &auth, &user, &q, &uri, &headers).await {
        Ok(versions) => versions,
        Err(e) if e.status == axum::http::StatusCode::NOT_FOUND => {
            // Repositories in an Ivy or sbt layout: the formats wave parses
            // each repository with its own `repoLayoutRef` (JVM-003).
            let by_key: std::collections::HashMap<String, String> = q.iter().cloned().collect();
            match crate::compat::formats::jvm::search::latest_by_layout(&state, &user, &by_key)
                .await?
            {
                Some(rev) => vec![rev],
                None => return Err(e),
            }
        }
        Err(e) => return Err(e),
    };
    Ok(([(header::CONTENT_TYPE, "text/plain")], versions[0].clone()).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn g(group: &str, artifact: &str, version: &str, classifier: Option<&str>) -> Gavc {
        Gavc {
            group: group.into(),
            artifact: artifact.into(),
            version: version.into(),
            classifier: classifier.map(Into::into),
        }
    }

    #[test]
    fn parses_maven_paths() {
        assert_eq!(
            parse("org/afs/lib/1.2/lib-1.2.jar"),
            Some(g("org.afs", "lib", "1.2", None))
        );
        assert_eq!(
            parse("org/afs/lib/1.2/lib-1.2-sources.jar"),
            Some(g("org.afs", "lib", "1.2", Some("sources")))
        );
        assert_eq!(
            parse("org/afs/lib/1.0-SNAPSHOT/lib-1.0-20240101.120000-3-tests.jar"),
            Some(g("org.afs", "lib", "1.0-SNAPSHOT", Some("tests")))
        );
        assert_eq!(parse("org/afs/lib/maven-metadata.xml"), None);
        assert_eq!(parse("org/afs/lib/1.2/other-1.2.jar"), None);
        assert_eq!(parse("lib/1.2/lib-1.2.jar"), None);
    }

    #[test]
    fn wanted_matches_any_subset() {
        let c = g("org.afs", "lib", "1.2", Some("sources"));
        let q = |pairs: &[(&str, &str)]| {
            Wanted::of(
                &pairs
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect::<Vec<_>>(),
            )
        };
        assert!(q(&[("a", "lib")]).matches(&c));
        assert!(q(&[("g", "org.afs"), ("c", "sources")]).matches(&c));
        assert!(!q(&[("c", "javadoc")]).matches(&c));
        assert!(!q(&[("c", "sources")]).matches(&g("org.afs", "lib", "1.2", None)));
        assert!(q(&[]).is_empty());
        assert_eq!(
            q(&[("g", "org.afs")]).path_prefix().as_deref(),
            Some("org/afs/")
        );
    }

    #[test]
    fn versions_are_newest_first_in_maven_order() {
        let found = vec![
            g("o", "l", "1.0", None),
            g("o", "l", "1.10", None),
            g("o", "l", "1.2", None),
            g("o", "l", "1.2", Some("sources")),
        ];
        assert_eq!(newest_first(&found), vec!["1.10", "1.2", "1.0"]);
        assert!(is_integration("1.0-SNAPSHOT"));
        assert!(!is_integration("1.0"));
    }
}
