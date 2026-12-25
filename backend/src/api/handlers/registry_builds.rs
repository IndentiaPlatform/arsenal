//! Dockerfile builds on a project's protected GitLab runner. The operator owns
//! the project, branch, Dockerfile and image. Only the expected SHA comes from
//! the browser. The registry process never executes user code or opens a socket
//! to a container runtime. See docs/registry-builds.md.

use std::{collections::HashSet, sync::LazyLock, time::Duration};

use arsenal_store::StorePool;
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
    Json, Router,
};
use regex::Regex;
use reqwest::{Client, RequestBuilder};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::json;
use sha2::{digest::CtOutput, Digest, Sha256};

use crate::{
    api::{validation::validate_outbound_internal_url, SharedState},
    config::secret_or_env,
    error::{AppError, Result},
    services::http_client::{internal_service_client_builder, read_body_capped},
};

/// Both instance-admin guards are installed at the mount in api/routes.rs.
pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/", get(list))
        .route("/{key}", get(detail).post(build))
        .route("/{key}/trigger", put(trigger))
        .layer(DefaultBodyLimit::max(4096))
}

/// Separate from admin auth. GitLab delivers one authenticated push event.
pub fn hooks() -> Router<SharedState> {
    Router::new()
        .route("/{key}", post(webhook))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
}

fn unavailable() -> AppError {
    AppError::ServiceUnavailable("Image builds are not configured correctly".into())
}

fn upstream() -> AppError {
    AppError::BadGateway("GitLab could not confirm the requested image build".into())
}

fn denied() -> AppError {
    AppError::Unauthorized("Invalid build trigger".into())
}

fn sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    key: String,
    project: u64,
    branch: String,
    image: String,
    dockerfile: String,
}

impl Plan {
    fn validate(&self) -> Result<()> {
        static NAME: LazyLock<Regex> =
            LazyLock::new(|| Regex::new("^[a-z][a-z0-9_]{0,47}$").unwrap());
        static IMAGE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[a-z0-9]+(?:(?:[._]|__|-+)[a-z0-9]+)*$").unwrap());
        static PATH: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^[a-zA-Z0-9_][a-zA-Z0-9._-]*(?:/[a-zA-Z0-9_][a-zA-Z0-9._-]*)*$").unwrap()
        });
        if !NAME.is_match(&self.key)
            || self.project == 0
            || self.branch.len() > 200
            || !PATH.is_match(&self.branch)
            || self.branch.contains("..")
            || self.image.len() > 255
            || !self.image.contains('/')
            || !self.image.split('/').all(|s| IMAGE.is_match(s))
            || self.dockerfile.len() > 200
            || !PATH.is_match(&self.dockerfile)
        {
            return Err(unavailable());
        }
        Ok(())
    }

    fn hook_token(&self) -> Result<Option<String>> {
        let name = format!("ARSENAL_IMAGE_WEBHOOK_{}", self.key.to_ascii_uppercase());
        let token = secret_or_env(&name).map_err(|_| unavailable())?;
        if token
            .as_deref()
            .is_some_and(|s| s.len() < 32 || !s.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err(unavailable());
        }
        Ok(token)
    }

    fn trigger_key(&self) -> String {
        // A changed project, branch or destination requires fresh opt-in.
        let digest = Sha256::digest(serde_json::to_vec(self).expect("serializable plan"));
        format!("registry.build.trigger.{}.{digest:x}", self.key)
    }

    async fn enabled(&self, db: &StorePool) -> Result<bool> {
        let value: Option<serde_json::Value> =
            arsenal_store::query_scalar("SELECT value FROM system_settings WHERE key = $1")
                .bind(self.trigger_key())
                .fetch_optional(db)
                .await?;
        Ok(value.and_then(|v| v.as_bool()).unwrap_or_default())
    }

    async fn set_enabled(&self, db: &StorePool, enabled: bool) -> Result<()> {
        arsenal_store::query(
            "INSERT INTO system_settings (key, value) VALUES ($1, $2) \
             ON CONFLICT (key) DO UPDATE SET value = $2, updated_at = NOW()",
        )
        .bind(self.trigger_key())
        .bind(json!(enabled))
        .execute(db)
        .await?;
        Ok(())
    }
}

fn parse_plans(raw: &str) -> Result<Vec<Plan>> {
    let plans: Vec<Plan> = serde_json::from_str(raw).map_err(|_| unavailable())?;
    let mut keys = HashSet::new();
    if plans.len() > 200 {
        return Err(unavailable());
    }
    for plan in &plans {
        plan.validate()?;
        if !keys.insert(&plan.key) {
            return Err(unavailable());
        }
    }
    Ok(plans)
}

fn plans() -> Result<Vec<Plan>> {
    parse_plans(&std::env::var("ARSENAL_IMAGE_BUILDS").unwrap_or_else(|_| "[]".into()))
}

fn plan(key: &str) -> Result<Plan> {
    plans()?
        .into_iter()
        .find(|p| p.key == key)
        .ok_or_else(|| AppError::NotFound("Unknown build plan".into()))
}

fn origin(raw: &str) -> Result<String> {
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
    validate_outbound_internal_url(raw, "GitLab origin").map_err(|_| unavailable())?;
    Ok(url.origin().ascii_serialization())
}

struct GitLab {
    base: String,
    token: String,
    client: Client,
}

#[derive(Deserialize)]
struct Branch {
    protected: bool,
    commit: Commit,
}
#[derive(Deserialize)]
struct Commit {
    id: String,
}

#[derive(Deserialize)]
struct Pipeline {
    id: u64,
    project_id: u64,
    sha: String,
    #[serde(rename = "ref")]
    branch: String,
    status: String,
    source: String,
    name: Option<String>,
    web_url: String,
}

#[derive(Deserialize)]
struct Job {
    id: u64,
    name: String,
    status: String,
}

#[derive(Serialize)]
struct Run {
    id: u64,
    commit: String,
    status: String,
    url: String,
    digest: Option<String>,
}

impl GitLab {
    fn configured() -> Result<Self> {
        Ok(Self {
            base: origin(&std::env::var("ARSENAL_IMAGE_GITLAB_URL").map_err(|_| unavailable())?)?,
            token: secret_or_env("ARSENAL_IMAGE_GITLAB_TOKEN")
                .map_err(|_| unavailable())?
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(unavailable)?,
            client: internal_service_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(12))
                .build()
                .map_err(|_| unavailable())?,
        })
    }

    fn project(&self, plan: &Plan) -> String {
        format!("{}/api/v4/projects/{}", self.base, plan.project)
    }

    async fn data(&self, request: RequestBuilder, limit: usize) -> Result<Vec<u8>> {
        let response = request
            .header("PRIVATE-TOKEN", &self.token)
            .send()
            .await
            .map_err(|_| upstream())?;
        if !response.status().is_success() {
            tracing::warn!(status = %response.status(), "GitLab build request failed");
            return Err(upstream());
        }
        read_body_capped(response, limit)
            .await
            .map_err(|_| upstream())
    }

    async fn json<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let bytes = self.data(request, 1024 * 1024).await?;
        serde_json::from_slice(&bytes).map_err(|_| upstream())
    }

    async fn head(&self, plan: &Plan) -> Result<String> {
        let branch: Branch = self
            .json(self.client.get(format!(
                "{}/repository/branches/{}",
                self.project(plan),
                urlencoding::encode(&plan.branch)
            )))
            .await?;
        if !branch.protected || !sha(&branch.commit.id) {
            return Err(AppError::Conflict(
                "Image builds require a protected branch".into(),
            ));
        }
        Ok(branch.commit.id)
    }

    fn run(&self, plan: &Plan, pipeline: Pipeline) -> Result<Run> {
        let url = reqwest::Url::parse(&pipeline.web_url).map_err(|_| upstream())?;
        if url.origin().ascii_serialization() != self.base
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.query().is_some()
            || pipeline.project_id != plan.project
            || pipeline.id == 0
            || pipeline.branch != plan.branch
            || !sha(&pipeline.sha)
            || pipeline.source != "api"
            || pipeline.name.as_deref() != Some(&format!("arsenal-{}", plan.key))
            || pipeline.status.len() > 32
        {
            return Err(upstream());
        }
        Ok(Run {
            id: pipeline.id,
            commit: pipeline.sha,
            status: pipeline.status,
            url: pipeline.web_url,
            digest: None,
        })
    }

    async fn latest(&self, plan: &Plan, commit: Option<&str>) -> Result<Option<Run>> {
        let mut req = self
            .client
            .get(format!("{}/pipelines", self.project(plan)))
            .query(&[
                ("ref", plan.branch.as_str()),
                ("source", "api"),
                ("per_page", "1"),
                ("name", &format!("arsenal-{}", plan.key)),
                ("order_by", "id"),
                ("sort", "desc"),
            ]);
        if let Some(sha) = commit {
            req = req.query(&[("sha", sha)]);
        }
        let pipelines: Vec<Pipeline> = self.json(req).await?;
        pipelines
            .into_iter()
            .next()
            .map(|p| self.run(plan, p))
            .transpose()
    }

    async fn start(&self, plan: &Plan, expected: &str, automatic: bool) -> Result<Run> {
        if !sha(expected) {
            return Err(AppError::Validation(
                "Expected a complete source commit SHA".into(),
            ));
        }
        let head = self.head(plan).await?;
        if head != expected {
            return Err(AppError::Conflict(
                "Branch moved. Refresh the build plan.".into(),
            ));
        }
        if let Some(run) = self.latest(plan, Some(expected)).await? {
            if run.commit != expected {
                return Err(upstream());
            }
            // Redeliveries do not start a second build. Failed builds can be
            // retried deliberately from Arsenal after the cause has been fixed.
            if automatic || !matches!(run.status.as_str(), "failed" | "canceled" | "skipped") {
                return Ok(run);
            }
        }
        // A create response may omit name and source. Verify the canonical
        // pipeline record before exposing a link or reporting acceptance.
        #[derive(Deserialize)]
        struct Created {
            id: u64,
        }
        let created: Created = self
            .json(
                self.client
                    .post(format!("{}/pipeline", self.project(plan)))
                    .json(&json!({"ref":plan.branch, "inputs": {
                        "arsenal_plan":plan.key, "arsenal_commit":expected,
                        "arsenal_image":plan.image, "arsenal_dockerfile":plan.dockerfile,
                    }})),
            )
            .await?;
        let pipeline = self
            .json(
                self.client
                    .get(format!("{}/pipelines/{}", self.project(plan), created.id)),
            )
            .await?;
        let run = self.run(plan, pipeline)?;
        if run.id != created.id {
            return Err(upstream());
        }
        // The CI template independently checks this before building.
        if run.commit != expected {
            return Err(AppError::Conflict(
                "Branch moved while scheduling the build".into(),
            ));
        }
        Ok(run)
    }

    async fn published_digest(&self, plan: &Plan, run: &Run) -> Result<String> {
        let base = self.project(plan);
        let jobs: Vec<Job> = self
            .json(self.client.get(format!(
                "{base}/pipelines/{}/jobs?scope%5B%5D=success&per_page=100",
                run.id
            )))
            .await?;
        let job = jobs
            .iter()
            .find(|job| job.name == "arsenal-buildah" && job.status == "success")
            .ok_or_else(upstream)?;
        let bytes = self
            .data(
                self.client
                    .get(format!("{base}/jobs/{}/artifacts/image.digest", job.id)),
                128,
            )
            .await?;
        let digest = std::str::from_utf8(&bytes).map_err(|_| upstream())?.trim();
        if !digest
            .strip_prefix("sha256:")
            .is_some_and(|v| v.len() == 64 && sha(v))
        {
            return Err(upstream());
        }
        Ok(digest.into())
    }
}

#[derive(Serialize)]
struct Detail {
    head: String,
    hook_configured: bool,
    hook_enabled: bool,
    latest: Option<Run>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    commit: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Trigger {
    enabled: bool,
}

#[derive(Deserialize)]
struct GitPush {
    project_id: u64,
    #[serde(rename = "ref")]
    git_ref: String,
    after: String,
}

async fn list() -> Result<Json<Vec<Plan>>> {
    plans().map(Json)
}

async fn verify_publication(db: &StorePool, plan: &Plan, ci: &GitLab, run: &mut Run) -> Result<()> {
    if run.status == "success" {
        // A green pipeline alone does not establish that the image was
        // published. Never pass a different or expired digest off as proof.
        run.status = "unverified".into();
        if let Ok(digest) = ci.published_digest(plan, run).await {
            let (repo, image) = plan.image.split_once('/').ok_or_else(unavailable)?;
            let actual: Option<String> = arsenal_store::query_scalar(
                "SELECT t.manifest_digest FROM oci_tags t \
                     JOIN repositories r ON r.id = t.repository_id \
                     WHERE r.key = $1 AND r.repo_type = 'local' AND t.name = $2 AND t.tag = $3",
            )
            .bind(repo)
            .bind(image)
            .bind(&run.commit)
            .fetch_optional(db)
            .await?;
            if actual.as_deref() == Some(&digest) {
                run.digest = Some(digest);
                run.status = "published".into();
            }
        }
    }
    Ok(())
}

async fn detail(State(state): State<SharedState>, Path(key): Path<String>) -> Result<Json<Detail>> {
    let plan = plan(&key)?;
    let ci = GitLab::configured()?;
    let (head, mut latest) = tokio::try_join!(ci.head(&plan), ci.latest(&plan, None))?;
    if let Some(run) = &mut latest {
        verify_publication(&state.db, &plan, &ci, run).await?;
    }
    let hook_configured = plan.hook_token()?.is_some();
    Ok(Json(Detail {
        head,
        latest,
        hook_configured,
        hook_enabled: hook_configured && plan.enabled(&state.db).await?,
    }))
}

async fn trigger(
    State(state): State<SharedState>,
    Path(key): Path<String>,
    Json(body): Json<Trigger>,
) -> Result<Json<Trigger>> {
    let plan = plan(&key)?;
    if body.enabled && plan.hook_token()?.is_none() {
        return Err(AppError::Conflict(
            "No webhook secret configured for this plan".into(),
        ));
    }
    plan.set_enabled(&state.db, body.enabled).await?;
    Ok(Json(body))
}

async fn submit(
    db: &StorePool,
    plan: &Plan,
    commit: &str,
    automatic: bool,
) -> Result<(StatusCode, Json<Run>)> {
    let ci = GitLab::configured()?;
    let lease = db
        .try_lease(&format!("image-build/{}", plan.key))
        .await?
        .ok_or_else(|| AppError::Conflict("This build plan is already being submitted".into()))?;
    // No DB connection or transaction stays open across these HTTP calls.
    let result = ci.start(plan, commit, automatic).await;
    lease.release().await;
    let run = result?;
    tracing::info!(plan = %plan.key, pipeline = run.id, automatic, commit, "Image build requested");
    Ok((StatusCode::ACCEPTED, Json(run)))
}

async fn build(
    State(state): State<SharedState>,
    Path(key): Path<String>,
    Json(body): Json<Revision>,
) -> Result<(StatusCode, Json<Run>)> {
    submit(&state.db, &plan(&key)?, &body.commit, false).await
}

fn valid_push(plan: &Plan, headers: &HeaderMap, event: &GitPush, expected: &str) -> bool {
    let Some(token) = headers.get("x-gitlab-token") else {
        return false;
    };
    let fingerprint = |bytes: &[u8]| CtOutput::<Sha256>::new(Sha256::digest(bytes));
    fingerprint(token.as_bytes()) == fingerprint(expected.as_bytes())
        && headers
            .get("x-gitlab-event")
            .is_some_and(|h| h == "Push Hook")
        && event.project_id == plan.project
        && event.git_ref == format!("refs/heads/{}", plan.branch)
        && sha(&event.after)
        && event.after.bytes().any(|b| b != b'0')
}

async fn webhook(
    State(state): State<SharedState>,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(event): Json<GitPush>,
) -> Result<StatusCode> {
    let plan = plan(&key).map_err(|_| denied())?;
    let token = plan.hook_token()?.ok_or_else(denied)?;
    if !valid_push(&plan, &headers, &event, &token) || !plan.enabled(&state.db).await? {
        return Err(denied());
    }
    // Never expose project details or pipeline links to webhook senders.
    let _ = submit(&state.db, &plan, &event.after, true).await?;
    Ok(StatusCode::ACCEPTED)
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::test_db_helpers as tdh;
    use wiremock::{
        matchers::{body_json, header, method, path, query_param},
        Mock, MockServer, ResponseTemplate,
    };

    fn example() -> Plan {
        Plan {
            key: "catalog".into(),
            project: 42,
            branch: "main".into(),
            image: "docker-hosted/team/catalog".into(),
            dockerfile: "ci/Dockerfile".into(),
        }
    }

    fn gitlab(server: &MockServer) -> GitLab {
        GitLab {
            base: server.uri(),
            token: "fixture".into(),
            client: internal_service_client_builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        }
    }

    fn pipeline(server: &MockServer, state: &str) -> serde_json::Value {
        json!({"id": 55, "project_id":42, "ref":"main", "sha":"a".repeat(40),
            "name":"arsenal-catalog", "source":"api", "status":state,
            "web_url":format!("{}/catalog/-/pipelines/55", server.uri())})
    }

    async fn branch(server: &MockServer, protected: bool) {
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/42/repository/branches/main"))
            .and(header("PRIVATE-TOKEN", "fixture"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "protected": protected,"commit":{"id":"a".repeat(40)}
            })))
            .mount(server)
            .await;
    }

    #[test]
    fn plans_are_operator_controlled() {
        let p = example();
        p.validate().unwrap();
        assert!(parse_plans(&json!([p, p]).to_string()).is_err());
        for path in [
            "../Dockerfile",
            "a//b",
            "/tmp/file",
            "foo/../Dockerfile",
            "-V",
            "a && b",
        ] {
            let mut plan = example();
            plan.dockerfile = path.into();
            assert!(plan.validate().is_err());
        }
        for image in [
            "registry:5000/repo",
            "other",
            "../project",
            "repo/app:latest",
        ] {
            let mut plan = example();
            plan.image = image.into();
            assert!(plan.validate().is_err());
        }
        for raw in [
            "http://gitlab.example.com",
            "https://user:pass@gitlab.example.com",
            "https://gitlab.example.com/api",
        ] {
            assert!(origin(raw).is_err());
        }
        assert!(serde_json::from_value::<Revision>(
            json!({"commit":"a".repeat(40),"image":"other"})
        )
        .is_err());
    }

    #[test]
    fn hooks_bind_project_branch_token_and_event() {
        let mut h = HeaderMap::new();
        let mut event = GitPush {
            project_id: 42,
            git_ref: "refs/heads/main".into(),
            after: "a".repeat(40),
        };
        let check = |h: &HeaderMap, e: &GitPush| valid_push(&example(), h, e, "token");
        assert!(!check(&h, &event));
        h.insert("x-gitlab-token", "token".parse().unwrap());
        h.insert("x-gitlab-event", "Push Hook".parse().unwrap());
        assert!(check(&h, &event));
        assert!(!valid_push(&example(), &h, &event, "other"));
        event.project_id = 43;
        assert!(!check(&h, &event));
        event.project_id = 42;
        event.git_ref = "refs/tags/main".into();
        assert!(!check(&h, &event));
        event.git_ref = "refs/heads/main".into();
        event.after = "0".repeat(40);
        assert!(!check(&h, &event));
    }

    #[tokio::test]
    async fn only_protected_current_head_is_sent_to_the_runner() {
        let s = MockServer::start().await;
        branch(&s, true).await;
        let sha = "a".repeat(40);
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/42/pipelines"))
            .and(query_param("name", "arsenal-catalog"))
            .and(query_param("sha", sha.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .expect(1)
            .mount(&s)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v4/projects/42/pipeline"))
            .and(header("PRIVATE-TOKEN", "fixture"))
            .and(body_json(json!({
                "ref":"main","inputs":{"arsenal_plan":"catalog","arsenal_commit":sha,
                "arsenal_image":"docker-hosted/team/catalog","arsenal_dockerfile":"ci/Dockerfile"}
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id":55})))
            .expect(1)
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/42/pipelines/55"))
            .respond_with(ResponseTemplate::new(200).set_body_json(pipeline(&s, "pending")))
            .expect(1)
            .mount(&s)
            .await;
        let ci = gitlab(&s);
        assert!(ci.start(&example(), &"b".repeat(40), false).await.is_err());
        let run = ci.start(&example(), &sha, false).await.unwrap();
        assert_eq!((run.id, run.commit), (55, sha));
        let other = MockServer::start().await;
        branch(&other, false).await;
        assert!(gitlab(&other).head(&example()).await.is_err());
    }

    #[tokio::test]
    async fn push_redelivery_is_idempotent_and_urls_stay_on_origin() {
        let s = MockServer::start().await;
        branch(&s, true).await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/42/pipelines"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!([pipeline(&s, "running")])),
            )
            .mount(&s)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&s)
            .await;
        let ci = gitlab(&s);
        let run = ci.start(&example(), &"a".repeat(40), true).await.unwrap();
        assert_eq!(run.id, 55);
        let mut spoofed = pipeline(&s, "running");
        spoofed["web_url"] = json!("https://example.org/");
        assert!(ci
            .run(&example(), serde_json::from_value(spoofed).unwrap())
            .is_err());
    }

    #[tokio::test]
    async fn trigger_persists_per_policy_and_digest_must_match_local_tag() {
        let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
            return;
        };
        let mut p = example();
        p.image = format!("{}/team/catalog", fx.repo_key);
        assert!(!p.enabled(&fx.pool).await.unwrap());
        p.set_enabled(&fx.pool, true).await.unwrap();
        assert!(p.enabled(&fx.pool).await.unwrap());
        let mut changed = p.clone();
        changed.branch = "release".into();
        assert!(!changed.enabled(&fx.pool).await.unwrap());
        p.set_enabled(&fx.pool, false).await.unwrap();
        assert!(!p.enabled(&fx.pool).await.unwrap());

        let s = MockServer::start().await;
        let ci = gitlab(&s);
        let digest = format!("sha256:{}", "b".repeat(64));
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/42/pipelines/55/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"name":"arsenal-buildah","id":9,"status":"success"}
            ])))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/42/jobs/9/artifacts/image.digest"))
            .respond_with(ResponseTemplate::new(200).set_body_string(&digest))
            .mount(&s)
            .await;
        let mut run = ci
            .run(&p, serde_json::from_value(pipeline(&s, "success")).unwrap())
            .unwrap();
        verify_publication(&fx.pool, &p, &ci, &mut run)
            .await
            .unwrap();
        assert_eq!(run.status, "unverified");
        arsenal_store::query("INSERT INTO oci_tags (repository_id, name, tag, manifest_digest, manifest_content_type) VALUES ($1,$2,$3,$4,$5)")
            .bind(fx.repo_id).bind("team/catalog").bind(&run.commit).bind(&digest).bind("application/vnd.oci.image.manifest.v1+json")
            .execute(&fx.pool).await.unwrap();
        run.status = "success".into();
        verify_publication(&fx.pool, &p, &ci, &mut run)
            .await
            .unwrap();
        assert_eq!(run.status, "published");
        assert_eq!(run.digest.as_deref(), Some(digest.as_str()));
        arsenal_store::query("DELETE FROM system_settings WHERE key = $1")
            .bind(p.trigger_key())
            .execute(&fx.pool)
            .await
            .unwrap();
        arsenal_store::query("DELETE FROM oci_tags WHERE repository_id = $1")
            .bind(fx.repo_id)
            .execute(&fx.pool)
            .await
            .unwrap();
        fx.teardown().await;
    }
}
