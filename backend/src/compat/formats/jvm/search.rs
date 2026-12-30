//! `GET /artifactory/api/search/latestVersion` (plan J2, JVM-003).
//!
//! `?g=<org>&a=<module>[&v=<version>][&repos=<k1,k2>]`: the highest revision
//! of the module as plain text. Every scanned repository's paths are parsed
//! with its own `repoLayoutRef` ([`super::layout`]), so Ivy, sbt and Maven
//! repositories answer the same question. Without `repos` every readable
//! local repository is scanned. Repositories the caller cannot read are
//! skipped; nothing found answers `404`.
//!
//! **MVP coordination:** `api/search/*` is not in the MVP baseline. If the MVP
//! adds an `api/search` router, this exact route moves there as a one-line
//! delegation to [`latest_version`].

use std::collections::HashMap;

use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::security::{db_err, ApiResult};

use super::layout;

/// Path the route is mounted on.
pub const LATEST_VERSION_PATH: &str = "/artifactory/api/search/latestVersion";

/// Upper bound on paths scanned per repository.
const PATH_CAP: i64 = 50_000;

/// Layout a repository uses when its compat row names none.
pub(super) fn default_layout(package_type: &str) -> &'static str {
    match package_type {
        "ivy" => "ivy-default",
        "sbt" => "sbt-default",
        _ => "maven-2-default",
    }
}

/// Storage path prefix under which `layout` keeps module `g:a`.
fn module_prefix(layout: &str, g: &str, a: &str) -> String {
    match layout {
        "maven-2-default" | "sbt-default" => format!("{}/{a}/", g.replace('.', "/")),
        "maven-1-default" => format!("{g}/"),
        _ => format!("{g}/{a}/"),
    }
}

/// Whether `rev` is wanted for the `v` filter: the version itself or one of
/// its integration revisions (`1.0-SNAPSHOT` covers `1.0-<timestamp>-<n>`).
fn matches_filter(rev: &str, v: Option<&str>) -> bool {
    match v {
        None => true,
        Some(v) => {
            let base = v.strip_suffix("-SNAPSHOT").unwrap_or(v);
            rev == v || rev == base || rev.starts_with(&format!("{base}-"))
        }
    }
}

/// Highest revision of `g:a` among `paths` stored under `layout`.
pub fn latest_in<'a>(
    layout: &str,
    paths: impl IntoIterator<Item = &'a str>,
    g: &str,
    a: &str,
    v: Option<&str>,
) -> Option<String> {
    paths
        .into_iter()
        .filter_map(|p| layout::parse(layout, p))
        .filter(|c| c.org == g && c.module == a && matches_filter(&c.revision, v))
        .map(|c| c.revision)
        .max_by(|x, y| layout::compare_versions(x, y))
}

struct Repo {
    id: Uuid,
    layout: String,
}

async fn repos(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    keys: Option<Vec<String>>,
) -> ApiResult<Vec<Repo>> {
    let rows: Vec<(Uuid, String, Option<String>)> = arsenal_store::query_as(
        "SELECT r.id, COALESCE(c.package_type, r.format::text), c.config->>'repoLayoutRef' \
         FROM repositories r LEFT JOIN compat_repo_config c ON c.repository_id = r.id \
         WHERE r.repo_type::text = 'local' AND r.key NOT LIKE '~deleting~%' \
         AND ($1::text[] IS NULL OR r.key = ANY($1)) ORDER BY r.key",
    )
    .bind(keys)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut out = Vec::new();
    for (id, pkg, layout) in rows {
        // The shared check: also honours a token's repository restriction.
        if crate::compat::auth::may_access_repo(state, user, id, "read").await? {
            let layout = layout.unwrap_or_else(|| default_layout(&pkg).to_string());
            out.push(Repo { id, layout });
        }
    }
    Ok(out)
}

/// The highest revision of `g:a` over every readable local repository (or
/// the `repos` list), each parsed with its own layout. `None` when `g` or
/// `a` is missing or nothing matches. Wave core's
/// `search::gavc::latest_version` owns [`LATEST_VERSION_PATH`] and asks this
/// when its Maven-layout search finds nothing (Ivy, sbt, JVM-003).
pub async fn latest_by_layout(
    state: &SharedState,
    user: &crate::api::middleware::auth::AuthExtension,
    q: &HashMap<String, String>,
) -> ApiResult<Option<String>> {
    let param = |k: &str| q.get(k).map(|s| s.trim()).filter(|s| !s.is_empty());
    let (Some(g), Some(a)) = (param("g"), param("a")) else {
        return Ok(None);
    };
    let keys = param("repos").map(|r| {
        r.split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(String::from)
            .collect::<Vec<_>>()
    });
    let mut best: Option<String> = None;
    for repo in repos(state, user, keys).await? {
        let paths: Vec<String> = arsenal_store::query_scalar(
            "SELECT path FROM artifacts WHERE repository_id = $1 AND is_deleted = false \
             AND starts_with(path, $2) LIMIT $3",
        )
        .bind(repo.id)
        .bind(module_prefix(&repo.layout, g, a))
        .bind(PATH_CAP)
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
        let found = latest_in(
            &repo.layout,
            paths.iter().map(String::as_str),
            g,
            a,
            param("v"),
        );
        best = [best, found]
            .into_iter()
            .flatten()
            .max_by(|x, y| layout::compare_versions(x, y));
    }
    Ok(best)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_over_ivy_layout() {
        let paths = [
            "org.ep/mod/1.0/ivys/ivy-1.0.xml",
            "org.ep/mod/1.0/jars/mod-1.0.jar",
            "org.ep/mod/1.2/ivys/ivy-1.2.xml",
            "org.ep/mod/1.10-SNAPSHOT/jars/mod-1.10-SNAPSHOT.jar",
            "org.ep/other/9.0/jars/other-9.0.jar",
        ];
        let latest = |v| latest_in("ivy-default", paths, "org.ep", "mod", v);
        assert_eq!(latest(None).as_deref(), Some("1.10-SNAPSHOT"));
        assert_eq!(latest(Some("1.2")).as_deref(), Some("1.2"));
        assert_eq!(
            latest(Some("1.10-SNAPSHOT")).as_deref(),
            Some("1.10-SNAPSHOT")
        );
        assert_eq!(latest(Some("3.0")), None);
        assert_eq!(
            latest_in("ivy-default", paths, "org.ep", "nope", None),
            None
        );
    }

    #[test]
    fn latest_over_maven_layout() {
        let paths = ["org/ep/lib/1.9/lib-1.9.jar", "org/ep/lib/1.10/lib-1.10.pom"];
        assert_eq!(
            latest_in("maven-2-default", paths, "org.ep", "lib", None).as_deref(),
            Some("1.10")
        );
    }

    #[test]
    fn prefixes_and_defaults() {
        assert_eq!(
            module_prefix("maven-2-default", "org.ep", "lib"),
            "org/ep/lib/"
        );
        assert_eq!(module_prefix("ivy-default", "org.ep", "lib"), "org.ep/lib/");
        assert_eq!(
            module_prefix("sbt-ivy-default", "org.ep", "lib"),
            "org.ep/lib/"
        );
        assert_eq!(module_prefix("maven-1-default", "org.ep", "lib"), "org.ep/");
        assert_eq!(default_layout("ivy"), "ivy-default");
        assert_eq!(default_layout("sbt"), "sbt-default");
        assert_eq!(default_layout("gradle"), "maven-2-default");
        assert!(matches_filter("1.0-20260101.1-1", Some("1.0-SNAPSHOT")));
        assert!(!matches_filter("1.01", Some("1.0")));
    }
}
