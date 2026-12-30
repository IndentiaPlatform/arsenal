//! Client checksum policy of maven/gradle local repositories (plan J4,
//! REQ-AF-FORMATS-JVM-007).
//!
//! Under `checksumPolicyType: "client-checksums"` (the default) a sidecar
//! `<path>.sha1|.md5|.sha256|.sha512` is served only when the client
//! supplied that checksum: as an `X-Checksum-*` header of the deploy (the
//! value is recorded and served from here) or as a sidecar file of its own
//! (recorded with no value; the native Maven route serves the stored file).
//! Anything else answers `404`. `server-generated-checksums` leaves every
//! sidecar to the native route, which computes it.
//!
//! The `maven-metadata.xml` and `.meta/prefixes.txt` sidecars are always
//! generated: their documents are generated too.

use axum::body::Body;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::content::deploy::Declared;
use crate::compat::error::ArtifactoryError;

use super::super::hooks::FmtRepo;

/// The sidecar extensions, as stored in `compat_fmt_client_checksums.algo`.
const ALGOS: [&str; 4] = ["sha1", "md5", "sha256", "sha512"];

/// `(base path, algorithm)` when `path` names a checksum sidecar.
pub fn sidecar(path: &str) -> Option<(&str, &'static str)> {
    ALGOS.into_iter().find_map(|algo| {
        path.strip_suffix(algo)
            .and_then(|b| b.strip_suffix('.'))
            .filter(|b| !b.is_empty() && !b.ends_with('/'))
            .map(|b| (b, algo))
    })
}

/// Whether the sidecars of `base` are always generated, whatever the policy.
fn always_generated(base: &str) -> bool {
    let name = base.rsplit('/').next().unwrap_or(base);
    name == "maven-metadata.xml"
        || base == ".meta/prefixes.txt"
        || base.ends_with("/.meta/prefixes.txt")
}

/// Whether the client checksum policy applies to `repo`: a maven/gradle
/// local or federated repository that keeps the default `client-checksums`.
pub fn applies(repo: &FmtRepo) -> bool {
    matches!(repo.package_type.as_str(), "maven" | "gradle")
        && matches!(repo.rclass.as_str(), "local" | "federated")
        && repo
            .config
            .get("checksumPolicyType")
            .and_then(|v| v.as_str())
            .is_none_or(|p| p == "client-checksums")
}

/// The rows a successful deploy of `path` records: `(path, algo, value)`.
/// A sidecar file records its base with no value; an artifact records the
/// checksums its deploy declared.
pub fn records(path: &str, declared: &Declared) -> Vec<(String, &'static str, Option<String>)> {
    if let Some((base, algo)) = sidecar(path) {
        return vec![(base.to_string(), algo, None)];
    }
    [
        ("sha1", &declared.sha1),
        ("md5", &declared.md5),
        ("sha256", &declared.sha256),
    ]
    .into_iter()
    .filter_map(|(algo, v)| v.clone().map(|v| (path.to_string(), algo, Some(v))))
    .collect()
}

/// What a read of a sidecar gets, given the recorded client checksum of its
/// base (`None` = no row, `Some(None)` = a stored sidecar file).
pub fn answer(method: &Method, path: &str, recorded: Option<Option<String>>) -> Option<Response> {
    match recorded {
        Some(None) => None,
        Some(Some(value)) => {
            let body = if *method == Method::HEAD {
                Body::empty()
            } else {
                Body::from(value)
            };
            Some(
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(body)
                    .unwrap_or_else(|_| StatusCode::OK.into_response()),
            )
        }
        None => Some(
            ArtifactoryError::not_found(format!(
                "Checksum not found: no client checksum is known for {path}"
            ))
            .into_response(),
        ),
    }
}

/// After a successful deploy into a maven/gradle local: replace what is
/// known about the deployed artifact (a redeploy forgets the old client
/// checksums) and record the new ones.
pub async fn on_deploy(state: &SharedState, repo: &FmtRepo, path: &str, declared: &Declared) {
    if !matches!(repo.package_type.as_str(), "maven" | "gradle") {
        return;
    }
    let rows = records(path, declared);
    if sidecar(path).is_none() {
        forget(state, repo.id, path, false).await;
    }
    for (base, algo, value) in rows {
        let res = arsenal_store::query(
            "INSERT INTO compat_fmt_client_checksums (repository_id, path, algo, value) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (repository_id, path, algo) DO UPDATE SET value = EXCLUDED.value",
        )
        .bind(repo.id)
        .bind(&base)
        .bind(algo)
        .bind(value)
        .execute(&state.db)
        .await;
        if let Err(e) = res {
            tracing::warn!(error = %e, repo = %repo.key, path = %base, "Client checksum not recorded");
        }
    }
}

/// After a successful delete of a file or folder.
pub async fn on_delete(state: &SharedState, repo: &FmtRepo, path: &str) {
    if !matches!(repo.package_type.as_str(), "maven" | "gradle") {
        return;
    }
    match sidecar(path) {
        Some((base, algo)) => {
            let _ = arsenal_store::query(
                "DELETE FROM compat_fmt_client_checksums \
                 WHERE repository_id = $1 AND path = $2 AND algo = $3",
            )
            .bind(repo.id)
            .bind(base)
            .bind(algo)
            .execute(&state.db)
            .await;
        }
        None => forget(state, repo.id, path, true).await,
    }
}

async fn forget(state: &SharedState, repo_id: Uuid, path: &str, folder: bool) {
    let prefix = format!("{}/", path.trim_end_matches('/'));
    let res = arsenal_store::query(
        "DELETE FROM compat_fmt_client_checksums WHERE repository_id = $1 \
         AND (path = $2 OR ($3 AND (path LIKE $4 || '%' ESCAPE '\\' OR $2 = '')))",
    )
    .bind(repo_id)
    .bind(path.trim_end_matches('/'))
    .bind(folder)
    .bind(crate::api::handlers::escape_like_literal(&prefix))
    .execute(&state.db)
    .await;
    if let Err(e) = res {
        tracing::warn!(error = %e, path, "Client checksums not forgotten");
    }
}

/// Before a read: a sidecar of a client-checksums local answers from the
/// recorded client checksum, or `404`.
pub async fn before_read(
    state: &SharedState,
    repo: &FmtRepo,
    method: &Method,
    path: &str,
) -> Option<Response> {
    let (base, algo) = sidecar(path)?;
    if always_generated(base) || !applies(repo) {
        return None;
    }
    let row: Result<Option<(Option<String>,)>, _> = arsenal_store::query_as(
        "SELECT value FROM compat_fmt_client_checksums \
         WHERE repository_id = $1 AND path = $2 AND algo = $3",
    )
    .bind(repo.id)
    .bind(base)
    .bind(algo)
    .fetch_optional(&state.db)
    .await;
    match row {
        Ok(recorded) => answer(method, path, recorded.map(|(v,)| v)),
        Err(e) => {
            // Never hide a sidecar because the bookkeeping failed.
            tracing::warn!(error = %e, path, "Client checksum lookup failed");
            None
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn sidecars_are_recognised_by_extension() {
        assert_eq!(
            sidecar("g/a/1/a-1.jar.sha1"),
            Some(("g/a/1/a-1.jar", "sha1"))
        );
        assert_eq!(sidecar("g/a/1/a-1.jar.md5"), Some(("g/a/1/a-1.jar", "md5")));
        assert_eq!(sidecar("a.sha256"), Some(("a", "sha256")));
        assert_eq!(sidecar("a.sha512"), Some(("a", "sha512")));
        assert_eq!(sidecar("g/a/1/a-1.jar"), None);
        assert_eq!(sidecar("g/a/1/sha1"), None);
        assert_eq!(sidecar("g/.sha1"), None);
        assert_eq!(sidecar(".sha1"), None);
    }

    #[test]
    fn metadata_sidecars_stay_generated() {
        assert!(always_generated("g/a/maven-metadata.xml"));
        assert!(always_generated("maven-metadata.xml"));
        assert!(always_generated(".meta/prefixes.txt"));
        assert!(!always_generated("g/a/1/a-1.pom"));
    }

    #[test]
    fn the_policy_applies_to_client_checksum_maven_locals() {
        assert!(applies(&repo("local", "maven", json!({}))));
        assert!(applies(&repo("federated", "gradle", json!({}))));
        assert!(applies(&repo(
            "local",
            "maven",
            json!({"checksumPolicyType": "client-checksums"})
        )));
        assert!(!applies(&repo(
            "local",
            "maven",
            json!({"checksumPolicyType": "server-generated-checksums"})
        )));
        assert!(!applies(&repo("remote", "maven", json!({}))));
        assert!(!applies(&repo("virtual", "maven", json!({}))));
        assert!(!applies(&repo("local", "ivy", json!({}))));
        assert!(!applies(&repo("local", "sbt", json!({}))));
    }

    #[test]
    fn deploys_record_declared_checksums_and_sidecar_files() {
        let declared = Declared {
            sha1: Some("a".repeat(40)),
            md5: None,
            sha256: Some("b".repeat(64)),
        };
        assert_eq!(
            records("g/a.jar", &declared),
            vec![
                ("g/a.jar".to_string(), "sha1", Some("a".repeat(40))),
                ("g/a.jar".to_string(), "sha256", Some("b".repeat(64))),
            ]
        );
        assert!(records("g/a.jar", &Declared::default()).is_empty());
        assert_eq!(
            records("g/a.jar.md5", &declared),
            vec![("g/a.jar".to_string(), "md5", None)]
        );
    }

    #[tokio::test]
    async fn reads_answer_from_the_record() {
        use http_body_util::BodyExt;
        let missing = answer(&Method::GET, "a.jar.sha1", None).unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let body = missing.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("Checksum"));

        assert!(answer(&Method::GET, "a.jar.sha1", Some(None)).is_none());

        let hit = answer(&Method::GET, "a.jar.sha1", Some(Some("abc".into()))).unwrap();
        assert_eq!(hit.status(), StatusCode::OK);
        let body = hit.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"abc");

        let head = answer(&Method::HEAD, "a.jar.sha1", Some(Some("abc".into()))).unwrap();
        let body = head.into_body().collect().await.unwrap().to_bytes();
        assert!(body.is_empty());
    }

    #[test]
    fn like_patterns_are_escaped() {
        assert_eq!(
            crate::api::handlers::escape_like_literal("a_b%c\\d/"),
            "a\\_b\\%c\\\\d/"
        );
    }

    #[tokio::test]
    async fn reads_outside_the_policy_are_left_alone() {
        let state = crate::compat::tests::test_state();
        let srv = repo(
            "local",
            "maven",
            json!({"checksumPolicyType": "server-generated-checksums"}),
        );
        let local = repo("local", "maven", json!({}));
        assert!(before_read(&state, &srv, &Method::GET, "g/a.jar.sha1")
            .await
            .is_none());
        assert!(before_read(&state, &local, &Method::GET, "g/a.jar")
            .await
            .is_none());
        assert!(
            before_read(&state, &local, &Method::GET, "g/maven-metadata.xml.sha1")
                .await
                .is_none()
        );
        // Bookkeeping hooks skip non-maven package types without the DB.
        let ivy = repo("local", "ivy", json!({}));
        on_deploy(&state, &ivy, "a.jar", &Declared::default()).await;
        on_delete(&state, &ivy, "a.jar").await;
    }
}
