//! Security of the compat package-client APIs (wave `formats`), end to end.
//!
//! The format routes are merged outside the compat auth layer, so every
//! handler authorises itself, and most of them authorise through in-process
//! requests on the router installed by `selfupstream::install`. These tests
//! build the router the way `run_server` does (`create_router`, then
//! `install`) and pin the review findings of the wave with negative tests:
//!
//! * finding 1: Terraform backend workspaces, locks and force-unlocks need
//!   `write` (`delete` for a force-unlock), and only the lock holder writes
//!   state or unlocks;
//! * finding 2: a format listing is refused to a caller whose read comes
//!   only from a path-scoped permission target;
//! * finding 3: a missing and a hidden repository answer alike;
//! * finding 4: a key pair registered through the Artifactory API is a
//!   native signing key, and `primaryKeyPairRef` its repository's native
//!   metadata key.
//!
//! The installed router is process-global (a `OnceLock`), so everything
//! runs in one test: one runtime, one database pool.
//!
//! ```sh
//! AK_TESTS_REQUIRE_DB=1 \
//! DATABASE_URL="postgresql://registry:registry@localhost:30432/artifact_registry" \
//!   cargo nextest run --run-ignored ignored-only --test compat_formats_security_tests
//! ```

#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::disallowed_methods)] // streaming-invariant: test file exempt — buffering response bodies in test assertions is not an artifact path (#1608)

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use artifact_keeper_backend::api::routes::create_router;
use artifact_keeper_backend::api::SharedState;
use artifact_keeper_backend::compat::formats::selfupstream;
use artifact_keeper_backend::models::user::User;
use artifact_keeper_backend::services::auth_service::AuthService;
use artifact_keeper_backend::services::signing_service::{verify_detached, SigningService};

use common::sso_support::{build_state, try_pool};

struct Reply {
    status: StatusCode,
    body: Value,
}

struct Fixture {
    pool: PgPool,
    state: SharedState,
    router: Router,
    tag: String,
    admin: User,
    admin_bearer: String,
    users: Vec<Uuid>,
    repos: Vec<String>,
    perms: Vec<String>,
}

impl Fixture {
    async fn new() -> Option<Self> {
        let pool = try_pool().await?;
        let state = build_state(pool.clone());
        let router = create_router(state.clone());
        selfupstream::install(router.clone(), "127.0.0.1:0");
        let tag = Uuid::new_v4().simple().to_string()[..10].to_string();
        let admin = seed_user(&pool, &format!("cfst-admin-{tag}"), true).await;
        let admin_bearer = mint(&pool, &state, &admin);
        Some(Self {
            pool,
            state,
            router,
            tag,
            admin,
            admin_bearer,
            users: Vec::new(),
            repos: Vec::new(),
            perms: Vec::new(),
        })
    }

    fn name(&self, what: &str) -> String {
        format!("cfst-{what}-{}", self.tag)
    }

    async fn user(&mut self, what: &str) -> (User, String) {
        let user = seed_user(&self.pool, &self.name(what), false).await;
        self.users.push(user.id);
        let bearer = mint(&self.pool, &self.state, &user);
        (user, bearer)
    }

    async fn send(&self, method: &str, uri: &str, bearer: &str, body: Option<Value>) -> Reply {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {bearer}"));
        let body = match body {
            Some(v) => {
                req = req.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let resp = self
            .router
            .clone()
            .oneshot(req.body(body).unwrap())
            .await
            .expect("router oneshot");
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 4 << 20)
            .await
            .expect("read body");
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        Reply { status, body }
    }

    async fn repo(&mut self, what: &str, package_type: &str) -> String {
        let key = self.name(what);
        let r = self
            .send(
                "PUT",
                &format!("/artifactory/api/repositories/{key}"),
                &self.admin_bearer,
                Some(json!({ "key": key, "rclass": "local", "packageType": package_type })),
            )
            .await;
        assert!(
            r.status.is_success(),
            "create {key}: {} {}",
            r.status,
            r.body
        );
        self.repos.push(key.clone());
        key
    }

    async fn perm(
        &mut self,
        what: &str,
        repo: &str,
        user: &User,
        actions: &[&str],
        exclude: &[&str],
    ) {
        let name = self.name(what);
        let r = self
            .send(
                "PUT",
                &format!("/artifactory/api/v2/security/permissions/{name}"),
                &self.admin_bearer,
                Some(json!({
                    "name": name,
                    "repo": {
                        "repositories": [repo],
                        "include-patterns": ["**"],
                        "exclude-patterns": exclude,
                        "actions": { "users": { user.username.clone(): actions } },
                    },
                })),
            )
            .await;
        assert!(
            r.status.is_success(),
            "permission {name}: {} {}",
            r.status,
            r.body
        );
        self.perms.push(name);
    }

    async fn teardown(self) {
        for p in &self.perms {
            let uri = format!("/artifactory/api/v2/security/permissions/{p}");
            self.send("DELETE", &uri, &self.admin_bearer, None).await;
        }
        for r in &self.repos {
            let uri = format!("/artifactory/api/repositories/{r}");
            self.send("DELETE", &uri, &self.admin_bearer, None).await;
        }
        for id in self.users.iter().chain(std::iter::once(&self.admin.id)) {
            let _ = sqlx::query("DELETE FROM users WHERE id = $1")
                .bind(id)
                .execute(&self.pool)
                .await;
        }
    }
}

fn mint(pool: &PgPool, state: &SharedState, user: &User) -> String {
    let auth = AuthService::new(pool.clone(), std::sync::Arc::new(state.config.clone()));
    auth.generate_tokens_with_scope(user, None, None)
        .expect("mint token")
        .access_token
}

async fn seed_user(pool: &PgPool, username: &str, is_admin: bool) -> User {
    sqlx::query_as(
        "INSERT INTO users (id, username, email, password_hash, auth_provider, is_admin, \
                            is_active, must_change_password, password_changed_at) \
         VALUES ($1, $2, $3, 'unused', 'local', $4, true, false, NOW() - INTERVAL '2 seconds') \
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(username)
    .bind(format!("{username}@compat.test"))
    .bind(is_admin)
    .fetch_one(pool)
    .await
    .expect("seed user")
}

const TF: &str = "/artifactory/api/terraform/remote/v2";

fn state_body() -> Value {
    use base64::Engine as _;
    use md5::Digest as _;
    let state = br#"{"version":4,"serial":1}"#;
    json!({"data": {"type": "state-versions", "attributes": {
        "serial": 1,
        "md5": hex::encode(md5::Md5::digest(state)),
        "state": base64::engine::general_purpose::STANDARD.encode(state),
    }}})
}

/// Finding 1: workspace creation, locks and state writes need `write`, a
/// force-unlock `delete`, and only the lock holder writes or unlocks.
async fn terraform_backend_writes_need_write(fx: &mut Fixture) {
    let org = fx.repo("tfb", "terraformbackend").await;
    let (reader, reader_b) = fx.user("tf-r").await;
    let (writer, writer_b) = fx.user("tf-w").await;
    let (other, other_b) = fx.user("tf-o").await;
    let (deleter, deleter_b) = fx.user("tf-d").await;
    fx.perm("tf-rp", &org, &reader, &["read"], &[]).await;
    fx.perm("tf-wp", &org, &writer, &["read", "write"], &[])
        .await;
    fx.perm("tf-op", &org, &other, &["read", "write"], &[])
        .await;
    fx.perm("tf-dp", &org, &deleter, &["read", "write", "delete"], &[])
        .await;

    let create = json!({"data": {"type": "workspaces", "attributes": {"name": "w1"}}});
    let uri = format!("{TF}/organizations/{org}/workspaces");
    let r = fx.send("POST", &uri, &reader_b, Some(create.clone())).await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "reader creates: {}",
        r.body
    );
    let r = fx.send("POST", &uri, &writer_b, Some(create)).await;
    assert_eq!(r.status, StatusCode::CREATED, "writer creates: {}", r.body);
    let id = r.body["data"]["id"].as_str().unwrap().to_string();

    let lock = format!("{TF}/workspaces/{id}/actions/lock");
    let r = fx.send("POST", &lock, &reader_b, Some(json!({}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "reader locks: {}", r.body);
    let r = fx.send("POST", &lock, &writer_b, Some(json!({}))).await;
    assert_eq!(r.status, StatusCode::OK, "writer locks: {}", r.body);

    let states = format!("{TF}/workspaces/{id}/state-versions");
    let r = fx.send("POST", &states, &other_b, Some(state_body())).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "state under another's lock");
    let unlock = format!("{TF}/workspaces/{id}/actions/unlock");
    let r = fx.send("POST", &unlock, &other_b, Some(json!({}))).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "unlock of another's lock");
    let force = format!("{TF}/workspaces/{id}/actions/force-unlock");
    let r = fx.send("POST", &force, &other_b, Some(json!({}))).await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "force-unlock without delete"
    );
    let r = fx.send("POST", &force, &reader_b, Some(json!({}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "force-unlock by a reader");

    let r = fx
        .send("POST", &states, &writer_b, Some(state_body()))
        .await;
    assert_eq!(
        r.status,
        StatusCode::CREATED,
        "holder writes state: {}",
        r.body
    );
    let r = fx.send("POST", &force, &deleter_b, Some(json!({}))).await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "force-unlock with delete: {}",
        r.body
    );

    // Finding 3: a hidden and a missing organization answer alike.
    let (_, outsider_b) = fx.user("tf-x").await;
    let hidden = fx
        .send(
            "GET",
            &format!("{TF}/organizations/{org}"),
            &outsider_b,
            None,
        )
        .await;
    let missing = fx
        .send(
            "GET",
            &format!("{TF}/organizations/{org}-none"),
            &outsider_b,
            None,
        )
        .await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND, "{}", hidden.body);
    assert_eq!(hidden.status, missing.status);
    assert_eq!(
        hidden.body,
        json!({"errors": [{
            "status": "404", "title": "Not Found",
            "detail": format!("organization {org} not found"),
        }]})
    );
}

/// Finding 2: a listing over the whole repository is refused to a caller
/// whose read is path-scoped; a repository-wide reader gets it.
async fn listings_need_whole_repository_read(fx: &mut Fixture) {
    let key = fx.repo("cmp", "composer").await;
    let (scoped, scoped_b) = fx.user("cmp-s").await;
    let (full, full_b) = fx.user("cmp-f").await;
    fx.perm("cmp-sp", &key, &scoped, &["read"], &["secret/**"])
        .await;
    fx.perm("cmp-fp", &key, &full, &["read"], &[]).await;
    let uri = format!("/artifactory/api/composer/{key}/packages.json");
    let r = fx.send("GET", &uri, &scoped_b, None).await;
    // Refused, whichever check answers first: the storage API's root read
    // (404, the root is no file a pattern selects) or the format layer's
    // whole-repository rule (403).
    assert!(
        matches!(r.status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
        "path-scoped listing: {} {}",
        r.status,
        r.body
    );
    assert!(r.body.get("packages").is_none(), "no listing: {}", r.body);
    let r = fx.send("GET", &uri, &full_b, None).await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "repository-wide listing: {}",
        r.body
    );
}

/// Finding 3: key pair and NuGet delete answers say nothing about a
/// repository the caller cannot see.
async fn hidden_repositories_answer_like_missing_ones(fx: &mut Fixture) {
    let deb = fx.repo("deb", "debian").await;
    let nuget = fx.repo("nug", "nuget").await;
    let (_, outsider_b) = fx.user("hid-x").await;
    for (seen, none) in [
        (
            format!("/artifactory/api/security/keypair/public/repositories/{deb}"),
            format!("/artifactory/api/security/keypair/public/repositories/{deb}-none"),
        ),
        (
            format!("/artifactory/api/nuget/{nuget}/Pkg/1.0.0"),
            format!("/artifactory/api/nuget/{nuget}-none/Pkg/1.0.0"),
        ),
    ] {
        let method = if seen.contains("/nuget/") {
            "DELETE"
        } else {
            "GET"
        };
        let a = fx.send(method, &seen, &outsider_b, None).await;
        let b = fx.send(method, &none, &outsider_b, None).await;
        assert!(!a.status.is_success(), "{seen}: {}", a.status);
        assert_eq!(a.status, b.status, "{seen}: {} / {}", a.body, b.body);
    }
}

/// A passphrase-protected OpenPGP signing key as (armored secret, armored
/// public), the way `gpg --armor --export-secret-keys` hands one over.
fn gpg_key(passphrase: &str) -> (String, String) {
    use pgp::composed::key::{KeyType, SecretKeyParamsBuilder};
    use pgp::composed::SignedPublicKey;
    use pgp::types::KeyVersion;
    use pgp::ArmorOptions;
    let mut params = SecretKeyParamsBuilder::default();
    params
        .version(KeyVersion::V4)
        .key_type(KeyType::EdDSALegacy)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id("cfst <cfst@compat.test>".into())
        .passphrase(Some(passphrase.to_string()));
    let mut rng = rand08::rngs::OsRng;
    let pw = passphrase.to_string();
    let secret = params
        .build()
        .unwrap()
        .generate(rng)
        .unwrap()
        .sign(&mut rng, move || pw)
        .unwrap();
    let public = SignedPublicKey::from(secret.clone())
        .to_armored_string(ArmorOptions::default())
        .unwrap();
    (
        secret.to_armored_string(ArmorOptions::default()).unwrap(),
        public,
    )
}

/// Finding 4: a key pair registered through the Artifactory API is a native
/// signing key. Set as `primaryKeyPairRef` it is the repository's native
/// metadata key, and the native signing service signs with it although it
/// was uploaded passphrase protected. It is refused deletion while in use;
/// clearing the reference turns native metadata signing off.
async fn key_pairs_are_native_signing_keys(fx: &mut Fixture) {
    let pair = fx.name("kp");
    let (secret, public) = gpg_key("s3cret");
    let r = fx
        .send(
            "POST",
            "/artifactory/api/security/keypair",
            &fx.admin_bearer,
            Some(json!({
                "pairName": pair, "pairType": "GPG", "alias": "cfst",
                "privateKey": secret, "publicKey": public, "passphrase": "s3cret",
            })),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "create pair: {}", r.body);
    let deb = fx.repo("kpd", "debian").await;
    let repo_uri = format!("/artifactory/api/repositories/{deb}");
    let r = fx
        .send(
            "POST",
            &repo_uri,
            &fx.admin_bearer,
            Some(json!({ "primaryKeyPairRef": pair })),
        )
        .await;
    assert!(
        r.status.is_success(),
        "set primaryKeyPairRef: {} {}",
        r.status,
        r.body
    );
    let repo_id: Uuid = sqlx::query_scalar("SELECT id FROM repositories WHERE key = $1")
        .bind(&deb)
        .fetch_one(&fx.pool)
        .await
        .unwrap();

    let signing = SigningService::new(fx.pool.clone(), &fx.state.config.jwt_secret);
    let key = signing
        .get_active_key_for_repo(repo_id)
        .await
        .unwrap()
        .expect("the pair is the native metadata key");
    assert_eq!(key.name, pair);
    assert_eq!(key.key_type, "gpg");
    assert_eq!(key.public_key_pem.trim(), public.trim());
    let sig = signing
        .sign_openpgp_detached(repo_id, b"Release\n")
        .await
        .unwrap()
        .expect("native signature");
    verify_detached(&public, b"Release\n", &sig).unwrap();
    let created: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM signing_key_audit WHERE signing_key_id = $1 AND action = 'created'",
    )
    .bind(key.id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(created, 1, "native audit records the pair");

    let pair_uri = format!("/artifactory/api/security/keypair/{pair}");
    let r = fx.send("GET", &pair_uri, &fx.admin_bearer, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["pairType"], "GPG");
    assert_eq!(r.body["alias"], "cfst");
    assert!(r.body.get("privateKey").is_none());
    let r = fx.send("DELETE", &pair_uri, &fx.admin_bearer, None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "in use: {}", r.body);

    let r = fx
        .send(
            "POST",
            &repo_uri,
            &fx.admin_bearer,
            Some(json!({ "primaryKeyPairRef": "" })),
        )
        .await;
    assert!(
        r.status.is_success(),
        "clear primaryKeyPairRef: {} {}",
        r.status,
        r.body
    );
    assert!(
        signing
            .get_active_key_for_repo(repo_id)
            .await
            .unwrap()
            .is_none(),
        "native metadata signing is off"
    );
    let r = fx.send("DELETE", &pair_uri, &fx.admin_bearer, None).await;
    assert_eq!(r.status, StatusCode::OK, "delete: {}", r.body);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM signing_keys WHERE id = $1")
        .bind(key.id)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "the native key is gone with the pair");
}

async fn run_all() {
    let Some(mut fx) = Fixture::new().await else {
        return;
    };
    terraform_backend_writes_need_write(&mut fx).await;
    listings_need_whole_repository_read(&mut fx).await;
    hidden_repositories_answer_like_missing_ones(&mut fx).await;
    key_pairs_are_native_signing_keys(&mut fx).await;
    fx.teardown().await;
}

/// The format handlers authorise through nested in-process requests on the
/// router, whose futures are large in a debug build: the scenario runs on a
/// thread with a server-sized stack.
#[test]
#[ignore = "requires PostgreSQL (DATABASE_URL)"]
fn format_apis_authorise_every_write_and_hide_unseen_repositories() {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(256 << 20)
                .enable_all()
                .build()
                .expect("runtime")
                .block_on(run_all())
        })
        .expect("spawn")
        .join()
        .expect("scenario");
}
