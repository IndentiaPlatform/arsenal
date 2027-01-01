//! JVM formats: maven family, ivy, sbt, gradle, p2 (plan J1-J8).

pub mod checksums;
pub mod layout;
pub mod maven_api;
pub mod p2;
pub mod remote;
pub mod search;
pub mod snapshots;
pub mod virtual_repo;

use async_trait::async_trait;
use axum::http::Method;
use axum::response::Response;
use axum::Router;

use crate::api::SharedState;
use crate::compat::content::deploy::Declared;

use super::hooks::{Deploy, FmtRepo, FormatHooks};

/// JVM REST routes inside the compat auth layer (exact paths only).
/// `api/search/latestVersion` is served by wave core's search router, which
/// asks [`search::latest_by_layout`] for the Ivy/sbt layouts.
pub fn rest_routes() -> Router<SharedState> {
    Router::new().merge(maven_api::routes())
}

/// Whether the package type is one of the maven family.
pub fn is_maven_family(package_type: &str) -> bool {
    matches!(package_type, "maven" | "gradle" | "ivy" | "sbt")
}

/// Whether `repo` stores maven-2 style paths in its own storage (a local or
/// federated repository with a maven-2 shaped layout).
fn stores_maven_paths(repo: &FmtRepo) -> bool {
    let layout = repo
        .config
        .get("repoLayoutRef")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| search::default_layout(&repo.package_type));
    matches!(repo.rclass.as_str(), "local" | "federated")
        && matches!(layout, "maven-2-default" | "sbt-default")
}

/// The content hooks of the maven family.
pub struct MavenHooks;

#[async_trait]
impl FormatHooks for MavenHooks {
    async fn before_deploy(&self, state: &SharedState, deploy: Deploy<'_>) -> Option<Response> {
        if stores_maven_paths(deploy.repo) {
            if let Some(renamed) = snapshots::rewrite(state, deploy.repo, deploy.path).await {
                *deploy.path = renamed;
            }
        }
        None
    }

    async fn after_deploy(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        declared: &Declared,
    ) {
        if matches!(repo.rclass.as_str(), "local" | "federated") {
            checksums::on_deploy(state, repo, path, declared).await;
        }
    }

    async fn after_delete(&self, state: &SharedState, repo: &FmtRepo, path: &str) {
        if matches!(repo.rclass.as_str(), "local" | "federated") {
            checksums::on_delete(state, repo, path).await;
        }
    }

    async fn before_read(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        method: &Method,
        path: &str,
    ) -> Option<Response> {
        if stores_maven_paths(repo) {
            if let Some(r) = snapshots::read_refusal(repo, path) {
                return Some(r);
            }
        }
        if let Some(r) = remote::before_read(state, repo, path).await {
            return Some(r);
        }
        checksums::before_read(state, repo, method, path).await
    }

    async fn after_read(
        &self,
        state: &SharedState,
        repo: &FmtRepo,
        path: &str,
        response: Response,
    ) -> Response {
        let response = remote::after_read(state, repo, path, response).await;
        virtual_repo::after_read(state, repo, path, response).await
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    fn repo(rclass: &str, pkg: &str, config: serde_json::Value) -> FmtRepo {
        FmtRepo {
            id: Uuid::nil(),
            key: "r".into(),
            rclass: rclass.into(),
            package_type: pkg.into(),
            config,
        }
    }

    #[test]
    fn maven_paths_live_in_local_maven2_repositories() {
        assert!(stores_maven_paths(&repo("local", "maven", json!({}))));
        assert!(stores_maven_paths(&repo("federated", "gradle", json!({}))));
        assert!(stores_maven_paths(&repo("local", "sbt", json!({}))));
        assert!(!stores_maven_paths(&repo("local", "ivy", json!({}))));
        assert!(stores_maven_paths(&repo(
            "local",
            "ivy",
            json!({"repoLayoutRef": "maven-2-default"})
        )));
        assert!(!stores_maven_paths(&repo(
            "local",
            "maven",
            json!({"repoLayoutRef": "maven-1-default"})
        )));
        assert!(!stores_maven_paths(&repo("remote", "maven", json!({}))));
        assert!(!stores_maven_paths(&repo("virtual", "maven", json!({}))));
    }

    #[tokio::test]
    async fn hooks_rename_and_refuse_only_in_scope() {
        let state = crate::compat::tests::test_state();
        let path = "g/a/1.0-SNAPSHOT/a-1.0-20260101.101010-1.jar";
        let props = Vec::new();
        for (rclass, expect) in [
            ("local", "g/a/1.0-SNAPSHOT/a-1.0-SNAPSHOT.jar"),
            ("remote", path),
        ] {
            let r = repo(
                rclass,
                "maven",
                json!({"snapshotVersionBehavior": "non-unique"}),
            );
            let mut p = path.to_string();
            let deploy = Deploy {
                repo: &r,
                path: &mut p,
                props: &props,
            };
            assert!(MavenHooks.before_deploy(&state, deploy).await.is_none());
            assert_eq!(p, expect, "{rclass}");
        }
        let meta = "g/a/1.0-SNAPSHOT/maven-metadata.xml";
        for (rclass, refused) in [("local", true), ("virtual", false)] {
            let r = repo(
                rclass,
                "maven",
                json!({"snapshotVersionBehavior": "deployer"}),
            );
            let got = MavenHooks.before_read(&state, &r, &Method::GET, meta).await;
            assert_eq!(got.is_some(), refused, "{rclass}");
        }
    }
}
