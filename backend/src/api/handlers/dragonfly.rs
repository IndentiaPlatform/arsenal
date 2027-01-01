//! Manual and automatic OCI preheat via Dragonfly Manager's Open API.
//! The operator controls both origins. Callers select an image and scope.
use std::{sync::LazyLock, time::Duration};

use axum::{
    extract::{Extension, Path, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    api::{
        middleware::auth::AuthExtension, validation::validate_outbound_internal_url, SharedState,
    },
    config::secret_or_env,
    error::{AppError, Result},
    services::http_client::{internal_service_client_builder, read_body_capped},
};

pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/preheat", post(submit))
        .route("/preheat/{id}", axum::routing::get(status))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Scope {
    #[default]
    SingleSeedPeer,
    AllSeedPeers,
    AllPeers,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Image {
    pub image: String,
    pub reference: String,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub scheduler_cluster_ids: Vec<u64>,
}

impl Image {
    pub(super) fn manifest(&self, registry: &str) -> Result<String> {
        static SEGMENT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[a-z0-9]+(?:(?:[._]|__|-+)[a-z0-9]+)*$").unwrap());
        static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,127}|sha256:[0-9a-f]{64})$").unwrap()
        });
        if self.scheduler_cluster_ids.len() > 64
            || self
                .scheduler_cluster_ids
                .iter()
                .enumerate()
                .any(|(i, id)| *id == 0 || self.scheduler_cluster_ids[..i].contains(id))
        {
            return Err(AppError::Validation(
                "Supply up to 64 distinct positive cluster IDs".into(),
            ));
        }
        if self.image.len() > 255
            || !self.image.split('/').all(|s| SEGMENT.is_match(s))
            || !REFERENCE.is_match(&self.reference)
        {
            return Err(AppError::Validation(
                "Expected an OCI image path and a tag or sha256 digest".into(),
            ));
        }
        Ok(format!(
            "{registry}/v2/{}/manifests/{}",
            self.image, self.reference
        ))
    }
}

fn unavailable() -> AppError {
    AppError::ServiceUnavailable("Dragonfly preheat is not configured correctly".into())
}

pub(super) fn origin(raw: &str) -> Result<String> {
    let url = reqwest::Url::parse(raw).map_err(|_| unavailable())?;
    if url.scheme() != "https"
        || url.path() != "/"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(unavailable());
    }
    validate_outbound_internal_url(raw, "Dragonfly endpoint").map_err(|_| unavailable())?;
    Ok(url.origin().ascii_serialization())
}

// Never relay Manager's args, headers, credentials, response body or network errors.
#[derive(Serialize, Deserialize)]
pub(super) struct Job {
    pub id: u64,
    pub state: String,
    #[serde(rename = "type")]
    kind: String,
}

pub(super) struct Manager {
    base: String,
    token: String,
    registry: String,
    client: reqwest::Client,
}

impl Manager {
    pub(super) fn configured() -> Result<Self> {
        let endpoint = |key| origin(&std::env::var(key).map_err(|_| unavailable())?);
        Ok(Self {
            base: endpoint("DRAGONFLY_MANAGER_URL")?,
            registry: endpoint("DRAGONFLY_REGISTRY_URL")?,
            token: secret_or_env("DRAGONFLY_TOKEN")
                .map_err(|_| unavailable())?
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(unavailable)?,
            client: internal_service_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(|_| unavailable())?,
        })
    }

    pub(super) async fn create(&self, image: Image) -> Result<Job> {
        let url = image.manifest(&self.registry)?;
        let mut job =
            json!({"type":"preheat","args":{"type":"image","url":url,"scope":image.scope}});
        if !image.scheduler_cluster_ids.is_empty() {
            job["scheduler_cluster_ids"] = json!(image.scheduler_cluster_ids);
        }
        let req = self
            .client
            .post(format!("{}/oapi/v1/jobs", self.base))
            .json(&job);
        self.send(req, None).await
    }

    pub(super) async fn get(&self, id: u64) -> Result<Job> {
        self.send(
            self.client.get(format!("{}/oapi/v1/jobs/{id}", self.base)),
            Some(id),
        )
        .await
    }

    async fn send(&self, req: reqwest::RequestBuilder, expected: Option<u64>) -> Result<Job> {
        let failed = || AppError::BadGateway("Dragonfly job request failed".into());
        let res = req
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| failed())?;
        if expected.is_some() && res.status() == StatusCode::NOT_FOUND {
            return Err(AppError::NotFound("Dragonfly job not found".into()));
        }
        if !res.status().is_success() {
            return Err(failed());
        }
        let bytes = read_body_capped(res, 256 * 1024)
            .await
            .map_err(|_| failed())?;
        let job: Job = serde_json::from_slice(&bytes).map_err(|_| failed())?;
        if job.kind != "preheat"
            || job.id == 0
            || expected.is_some_and(|id| id != job.id)
            || !matches!(
                job.state.as_str(),
                "PENDING" | "RECEIVED" | "STARTED" | "RETRY" | "SUCCESS" | "FAILURE"
            )
        {
            return Err(failed());
        }
        Ok(job)
    }
}

async fn submit(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Json(image): Json<Image>,
) -> Result<(StatusCode, Json<Job>)> {
    let job = Manager::configured()?.create(image.clone()).await?;
    // The remote job already exists. Always return its ID to avoid duplicate
    // submissions if the local history write is briefly unavailable.
    if super::registry_distribution::record_preheat(&state.db, &auth.username, image, &job)
        .await
        .is_err()
    {
        tracing::warn!(id = job.id, "Dragonfly job created without local history");
    }
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn status(Path(id): Path<u64>) -> Result<Json<Job>> {
    Manager::configured()?.get(id).await.map(Json)
}

#[cfg(ak_test_shard = "handlers-1")]
#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{
        matchers::{body_json, header, method, path},
        Mock, MockServer, ResponseTemplate,
    };

    fn image(name: &str, tag: &str) -> Image {
        Image {
            image: name.into(),
            reference: tag.into(),
            scope: Scope::default(),
            scheduler_cluster_ids: vec![],
        }
    }

    fn manager(server: &MockServer) -> Manager {
        Manager {
            base: server.uri(),
            registry: "https://registry.example.org".into(),
            token: "fixture".into(),
            client: internal_service_client_builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        }
    }

    #[test]
    fn only_operator_origins_and_oci_references() {
        for url in [
            "http://mgr.example.org",
            "https://me@mgr.example.org",
            "https://127.0.0.1",
            "https://mgr.example.org/jobs",
            "https://mgr.example.org/?x",
        ] {
            assert!(origin(url).is_err());
        }
        let base = origin("https://registry.example.org:8443/").unwrap();
        for bad in [
            "../other",
            "a//b",
            "a/%2e%2e",
            "a?b",
            "https://evil",
            "/app",
            "a\\b",
        ] {
            assert!(image(bad, "latest").manifest(&base).is_err());
        }
        for bad in ["..", "bad?x", "tag/extra", "sha256:f", "#hash"] {
            assert!(image("repo/app", bad).manifest(&base).is_err());
        }
        assert!(image("repo/app", &format!("sha256:{}", "a".repeat(64)))
            .manifest(&base)
            .is_ok());
    }

    #[tokio::test]
    async fn submits_manifest_and_returns_only_public_status() {
        let server = MockServer::start().await;
        let mgr = manager(&server);
        let job = |state: &str| {
            ResponseTemplate::new(200).set_body_json(json!({
                "type":"preheat","id":13,"state":state,"args":{"password":"private"}
            }))
        };
        Mock::given(method("POST")).and(path("/oapi/v1/jobs"))
            .and(header("authorization","Bearer fixture"))
            .and(body_json(json!({"type":"preheat","args":{"type":"image","url":"https://registry.example.org/v2/local/team/app/manifests/v1","scope":"single_seed_peer"}})))
            .respond_with(job("PENDING")).expect(1).mount(&server).await;
        Mock::given(method("GET"))
            .and(path("/oapi/v1/jobs/13"))
            .and(header("authorization", "Bearer fixture"))
            .respond_with(job("SUCCESS"))
            .expect(1)
            .mount(&server)
            .await;
        let submitted = mgr.create(image("local/team/app", "v1")).await.unwrap();
        assert_eq!(submitted.state, "PENDING");
        let done = mgr.get(submitted.id).await.unwrap();
        assert_eq!(
            serde_json::to_value(done).unwrap(),
            json!({"id":13,"type":"preheat","state":"SUCCESS"})
        );
    }

    #[tokio::test]
    async fn submits_to_selected_clusters_and_rejects_bad_ids() {
        let server = MockServer::start().await;
        let mgr = manager(&server);
        Mock::given(method("POST")).and(path("/oapi/v1/jobs"))
            .and(body_json(json!({"type":"preheat", "args":{"type":"image","url":"https://registry.example.org/v2/local/team/app/manifests/v2","scope":"all_peers"},"scheduler_cluster_ids":[1,3]})))
            .respond_with(ResponseTemplate::new(202).set_body_json(json!({"id":8,"type":"preheat","state":"PENDING"}))).expect(1).mount(&server).await;
        let mut input = image("local/team/app", "v2");
        input.scope = Scope::AllPeers;
        input.scheduler_cluster_ids = vec![1, 3];
        assert_eq!(mgr.create(input.clone()).await.unwrap().id, 8);
        for ids in [vec![0], vec![1, 1], (1..=65).collect()] {
            input.scheduler_cluster_ids = ids;
            assert!(mgr.create(input.clone()).await.is_err());
        }
    }

    #[tokio::test]
    async fn rejects_redirects_unrelated_jobs_and_manager_errors() {
        let server = MockServer::start().await;
        let mgr = manager(&server);
        for (i, response) in [
            ResponseTemplate::new(302).insert_header("location", "/unexpected"),
            ResponseTemplate::new(200)
                .set_body_json(json!({"id":2,"state":"SUCCESS","type":"delete"})),
            ResponseTemplate::new(401).set_body_string("private"),
            ResponseTemplate::new(200).set_body_string("x".repeat(256 * 1024 + 1)),
        ]
        .into_iter()
        .enumerate()
        {
            let id = (i + 1) as u64;
            Mock::given(path(format!("/oapi/v1/jobs/{id}")))
                .respond_with(response)
                .mount(&server)
                .await;
            assert!(matches!(mgr.get(id).await, Err(AppError::BadGateway(_))));
        }
        assert_eq!(server.received_requests().await.unwrap().len(), 4);
    }
}
