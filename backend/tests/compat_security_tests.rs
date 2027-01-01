//! Security of the Artifactory compatibility layer (`compat`), end to end.
//!
//! Every request goes through the full router (`api::routes::create_router`)
//! against a real database, authenticated with real JWTs, so the native
//! visibility middleware, the compat auth middleware and the path-grant hooks
//! all run exactly as in production. Each case pins one finding of the MVP
//! review (`compat/REVIEW-2026-11-23.md`) with its negative test:
//!
//! * path-scoped permission targets authorise native writes inside their
//!   include/exclude patterns and nowhere else;
//! * finding 1: a folder `DELETE` is refused, and deletes nothing, when one
//!   file in it is outside the caller's path grant;
//! * finding 2: `X-Explode-Archive` checks every entry against the grant;
//! * finding 7: overwriting needs `delete` (or an admin that can reach the
//!   repository);
//! * finding 4: build-info is hidden from users without read on the build;
//! * finding 3: a repository-restricted admin token is refused the
//!   instance-wide compat APIs, and a read-only token cannot delete builds.
//!
//! Requires an isolated IndentiaDB tenant:
//!
//! ```sh
//! AK_TESTS_REQUIRE_DB=1 \
//! node scripts/indentiadb/registry-e2e.mjs --with-engine \
//!   cargo nextest run --run-ignored ignored-only --test compat_security_tests
//! ```

#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::disallowed_methods)] // streaming-invariant: test file exempt — buffering response bodies in test assertions is not an artifact path (#1608)

mod common;

use std::io::Write;

use arsenal_store::StorePool;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

use arsenal_backend::api::routes::create_router;
use arsenal_backend::api::SharedState;
use arsenal_backend::models::user::User;
use arsenal_backend::services::auth_service::AuthService;

use common::sso_support::{build_state, build_state_with_config, test_config, try_pool};

// ===========================================================================
// Harness
// ===========================================================================

/// One test's world: a database, the router state, an admin, and everything
/// the test created (removed again on [`Fixture::teardown`]).
struct Fixture {
    pool: StorePool,
    state: SharedState,
    tag: String,
    admin: User,
    admin_bearer: String,
    users: Vec<Uuid>,
    repos: Vec<String>,
    perms: Vec<String>,
    builds: Vec<String>,
}

/// A response: status and body (JSON when it parses, else a string).
struct Reply {
    status: StatusCode,
    body: Value,
}

impl Fixture {
    async fn new() -> Option<Self> {
        let pool = try_pool().await?;
        let state = build_state(pool.clone());
        let tag = Uuid::new_v4().simple().to_string()[..10].to_string();
        let admin = seed_user(&pool, &format!("cst-admin-{tag}"), true).await;
        let admin_bearer = Self::mint(&pool, &state, &admin, None, None);
        Some(Self {
            pool,
            state,
            tag,
            admin,
            admin_bearer,
            users: Vec::new(),
            repos: Vec::new(),
            perms: Vec::new(),
            builds: Vec::new(),
        })
    }

    /// A JWT for `user`, optionally narrowed by action scopes and a
    /// repository allow-list.
    fn mint(
        pool: &StorePool,
        state: &SharedState,
        user: &User,
        scopes: Option<Vec<String>>,
        repos: Option<Vec<Uuid>>,
    ) -> String {
        let auth = AuthService::new(pool.clone(), std::sync::Arc::new(state.config.clone()));
        auth.generate_tokens_with_scope(user, scopes, repos)
            .expect("mint token")
            .access_token
    }

    fn token(&self, user: &User, scopes: Option<&[&str]>, repos: Option<Vec<Uuid>>) -> String {
        let scopes = scopes.map(|s| s.iter().map(|x| x.to_string()).collect());
        Self::mint(&self.pool, &self.state, user, scopes, repos)
    }

    fn name(&self, what: &str) -> String {
        format!("cst-{what}-{}", self.tag)
    }

    /// A non-admin user plus an unrestricted bearer for it.
    async fn user(&mut self, what: &str) -> (User, String) {
        let user = seed_user(&self.pool, &self.name(what), false).await;
        self.users.push(user.id);
        let bearer = self.token(&user, None, None);
        (user, bearer)
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        bearer: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Reply {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {bearer}"));
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let resp = create_router(self.state.clone())
            .oneshot(req.body(Body::from(body)).unwrap())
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

    async fn json(&self, method: &str, uri: &str, bearer: &str, body: Value) -> Reply {
        self.send(
            method,
            uri,
            bearer,
            &[("content-type", "application/json")],
            body.to_string().into_bytes(),
        )
        .await
    }

    async fn get(&self, uri: &str, bearer: &str) -> Reply {
        self.send("GET", uri, bearer, &[], Vec::new()).await
    }

    async fn put_file(&self, repo: &str, path: &str, bearer: &str, data: &[u8]) -> Reply {
        let uri = format!("/artifactory/{repo}/{path}");
        self.send("PUT", &uri, bearer, &[], data.to_vec()).await
    }

    /// A generic local repository, created through the compat repository API.
    async fn repo(&mut self, what: &str) -> (String, Uuid) {
        let key = self.name(what);
        let r = self
            .json(
                "PUT",
                &format!("/artifactory/api/repositories/{key}"),
                &self.admin_bearer,
                json!({ "key": key, "rclass": "local", "packageType": "generic" }),
            )
            .await;
        assert!(
            r.status.is_success(),
            "create repo {key}: {} {}",
            r.status,
            r.body
        );
        self.repos.push(key.clone());
        let id: Uuid = arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
            .bind(&key)
            .fetch_one(&self.pool)
            .await
            .expect("repo id");
        (key, id)
    }

    /// Create or replace a v2 permission target on `repo` for one user.
    async fn perm(
        &mut self,
        what: &str,
        repo: &str,
        user: &User,
        actions: &[&str],
        include: &[&str],
        exclude: &[&str],
    ) {
        let name = self.name(what);
        let r = self
            .json(
                "PUT",
                &format!("/artifactory/api/v2/security/permissions/{name}"),
                &self.admin_bearer,
                json!({
                    "name": name,
                    "repo": {
                        "repositories": [repo],
                        "include-patterns": include,
                        "exclude-patterns": exclude,
                        "actions": { "users": { user.username.clone(): actions } },
                    },
                }),
            )
            .await;
        assert!(
            r.status.is_success(),
            "permission {name}: {} {}",
            r.status,
            r.body
        );
        if !self.perms.contains(&name) {
            self.perms.push(name);
        }
    }

    /// Whether `repo/path` exists, as the admin sees it.
    async fn exists(&self, repo: &str, path: &str) -> bool {
        let r = self
            .get(&format!("/artifactory/{repo}/{path}"), &self.admin_bearer)
            .await;
        match r.status {
            StatusCode::OK => true,
            StatusCode::NOT_FOUND => false,
            other => panic!("GET {repo}/{path} as admin: {other} {}", r.body),
        }
    }

    async fn publish_build(&mut self, name: &str, number: &str, bearer: &str) {
        let r = self
            .json(
                "PUT",
                "/artifactory/api/build",
                bearer,
                json!({
                    "name": name,
                    "number": number,
                    "started": "2026-01-01T00:00:00.000+0000",
                    "properties": { "buildInfo.env.SECRET": "hunter2" },
                    "modules": [],
                }),
            )
            .await;
        assert!(
            r.status.is_success(),
            "publish build {name}: {} {}",
            r.status,
            r.body
        );
        if !self.builds.contains(&name.to_string()) {
            self.builds.push(name.to_string());
        }
    }

    /// Best-effort removal of everything this fixture created.
    async fn teardown(self) {
        for b in &self.builds {
            let uri = format!("/artifactory/api/build/{b}?deleteAll=1&artifacts=0");
            self.send("DELETE", &uri, &self.admin_bearer, &[], Vec::new())
                .await;
        }
        for p in &self.perms {
            let uri = format!("/artifactory/api/v2/security/permissions/{p}");
            self.send("DELETE", &uri, &self.admin_bearer, &[], Vec::new())
                .await;
        }
        for r in &self.repos {
            let uri = format!("/artifactory/api/repositories/{r}");
            self.send("DELETE", &uri, &self.admin_bearer, &[], Vec::new())
                .await;
        }
        for id in self.users.iter().chain(std::iter::once(&self.admin.id)) {
            let _ = arsenal_store::query("DELETE FROM users WHERE id = $1")
                .bind(id)
                .execute(&self.pool)
                .await;
        }
    }
}

/// An active local user whose credentials predate any token minted for it.
async fn seed_user(pool: &StorePool, username: &str, is_admin: bool) -> User {
    arsenal_store::query_as(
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

/// A zip holding `entries` (name, content).
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        w.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

macro_rules! fixture {
    () => {
        match Fixture::new().await {
            Some(fx) => fx,
            None => return,
        }
    };
}

// ===========================================================================
// Path-scoped grants on native writes
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn path_grant_authorises_native_writes_only_inside_its_patterns() {
    let mut fx = fixture!();
    let (repo, _) = fx.repo("pg").await;
    let (user, bearer) = fx.user("pg-u").await;

    // No grant at all: the private repository refuses the write.
    let r = fx.put_file(&repo, "a/none.txt", &bearer, b"x").await;
    assert!(!r.status.is_success(), "write without grant: {}", r.status);

    fx.perm(
        "pg-p",
        &repo,
        &user,
        &["read", "write"],
        &["a/**"],
        &["a/private/**"],
    )
    .await;

    let r = fx.put_file(&repo, "a/in.txt", &bearer, b"in").await;
    assert_eq!(r.status, StatusCode::CREATED, "inside include: {}", r.body);
    assert!(fx.exists(&repo, "a/in.txt").await);

    let r = fx.put_file(&repo, "b/out.txt", &bearer, b"out").await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "outside include: {}",
        r.body
    );
    assert!(!fx.exists(&repo, "b/out.txt").await);

    let r = fx.put_file(&repo, "a/private/x.txt", &bearer, b"ex").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "excluded path: {}", r.body);
    assert!(!fx.exists(&repo, "a/private/x.txt").await);

    fx.teardown().await;
}

// ===========================================================================
// Finding 1: folder DELETE honours include/exclude per file
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn folder_delete_is_refused_whole_when_one_file_is_excluded() {
    let mut fx = fixture!();
    let (repo, _) = fx.repo("fd").await;
    let (user, bearer) = fx.user("fd-u").await;
    let admin = fx.admin_bearer.clone();
    for path in ["d/ok.txt", "d/key.secret", "e/ok.txt"] {
        let r = fx.put_file(&repo, path, &admin, b"seed").await;
        assert_eq!(r.status, StatusCode::CREATED, "seed {path}: {}", r.body);
    }
    fx.perm(
        "fd-p",
        &repo,
        &user,
        &["read", "write", "delete"],
        &["**"],
        &["**/*.secret"],
    )
    .await;

    let r = fx
        .send(
            "DELETE",
            &format!("/artifactory/{repo}/d"),
            &bearer,
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "folder with excluded file: {}",
        r.body
    );
    assert!(fx.exists(&repo, "d/ok.txt").await, "nothing is deleted");
    assert!(
        fx.exists(&repo, "d/key.secret").await,
        "the excluded file survives"
    );

    // A folder holding only granted files is deleted.
    let r = fx
        .send(
            "DELETE",
            &format!("/artifactory/{repo}/e"),
            &bearer,
            &[],
            Vec::new(),
        )
        .await;
    assert!(
        r.status.is_success(),
        "granted folder: {} {}",
        r.status,
        r.body
    );
    assert!(!fx.exists(&repo, "e/ok.txt").await);

    fx.teardown().await;
}

// ===========================================================================
// Finding 2: X-Explode-Archive decides the grant per entry
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn explode_checks_every_entry_against_the_path_grant() {
    let mut fx = fixture!();
    let (repo, _) = fx.repo("ex").await;
    let (user, bearer) = fx.user("ex-u").await;
    // The grant covers the zip's own path, not what it unpacks to.
    fx.perm("ex-p", &repo, &user, &["read", "write"], &["up/*.zip"], &[])
        .await;

    let explode = [("x-explode-archive", "true")];
    let zip = zip_of(&[("evil.jar", b"payload")]);
    let r = fx
        .send(
            "PUT",
            &format!("/artifactory/{repo}/up/x.zip"),
            &bearer,
            &explode,
            zip,
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "entry outside grant: {}",
        r.body
    );
    assert!(!fx.exists(&repo, "up/evil.jar").await);

    // Widen the grant to the folder: the same explode now unpacks.
    fx.perm(
        "ex-p",
        &repo,
        &user,
        &["read", "write"],
        &["up/**"],
        &["up/*.secret"],
    )
    .await;
    let zip = zip_of(&[("ok.txt", b"fine"), ("k.secret", b"no")]);
    let r = fx
        .send(
            "PUT",
            &format!("/artifactory/{repo}/up/y.zip"),
            &bearer,
            &explode,
            zip,
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "one excluded entry: {}",
        r.body
    );
    assert!(
        !fx.exists(&repo, "up/ok.txt").await,
        "the explode is all or nothing"
    );

    let zip = zip_of(&[("ok.txt", b"fine")]);
    let r = fx
        .send(
            "PUT",
            &format!("/artifactory/{repo}/up/z.zip"),
            &bearer,
            &explode,
            zip,
        )
        .await;
    assert!(
        r.status.is_success(),
        "granted entries: {} {}",
        r.status,
        r.body
    );
    assert!(fx.exists(&repo, "up/ok.txt").await);
    assert!(
        !fx.exists(&repo, "up/z.zip").await,
        "the zip itself is not stored"
    );

    fx.teardown().await;
}

// ===========================================================================
// Review 2026-11-24b item 3: checksum deploy reads its candidate under the
// candidate's own path grant
// ===========================================================================

fn sha1_hex(data: &[u8]) -> String {
    use sha1::Digest;
    hex::encode(sha1::Sha1::digest(data))
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn checksum_deploy_cannot_copy_an_excluded_file() {
    let mut fx = fixture!();
    let (repo, _) = fx.repo("cd").await;
    let (user, bearer) = fx.user("cd-u").await;
    let admin = fx.admin_bearer.clone();
    let secret = format!("secret {}", fx.tag).into_bytes();
    let public = format!("public {}", fx.tag).into_bytes();
    for (path, data) in [("secret/key", &secret), ("pub/seed.txt", &public)] {
        let r = fx.put_file(&repo, path, &admin, data).await;
        assert_eq!(r.status, StatusCode::CREATED, "seed {path}: {}", r.body);
    }
    fx.perm(
        "cd-p",
        &repo,
        &user,
        &["read", "write"],
        &["**"],
        &["secret/**"],
    )
    .await;

    // The excluded file is not readable directly ...
    let r = fx
        .get(&format!("/artifactory/{repo}/secret/key"), &bearer)
        .await;
    assert!(!r.status.is_success(), "direct read: {}", r.status);
    // ... nor by naming its checksum in a deploy to a granted path.
    let sum = sha1_hex(&secret);
    let headers = [
        ("x-checksum-deploy", "true"),
        ("x-checksum-sha1", sum.as_str()),
    ];
    let r = fx
        .send(
            "PUT",
            &format!("/artifactory/{repo}/pub/x"),
            &bearer,
            &headers,
            Vec::new(),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "checksum of an excluded file: {}",
        r.body
    );
    assert!(!fx.exists(&repo, "pub/x").await, "nothing was copied");

    // A granted candidate still deploys by checksum.
    let sum = sha1_hex(&public);
    let headers = [
        ("x-checksum-deploy", "true"),
        ("x-checksum-sha1", sum.as_str()),
    ];
    let r = fx
        .send(
            "PUT",
            &format!("/artifactory/{repo}/pub/y"),
            &bearer,
            &headers,
            Vec::new(),
        )
        .await;
    assert!(
        r.status.is_success(),
        "checksum of a granted file: {} {}",
        r.status,
        r.body
    );
    assert!(fx.exists(&repo, "pub/y").await);

    fx.teardown().await;
}

// ===========================================================================
// Finding 7: overwrite needs delete, or an admin that can reach the repo
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn overwrite_needs_delete_and_binds_the_token_restriction() {
    let mut fx = fixture!();
    let (repo, repo_id) = fx.repo("ow").await;
    let (_, other_id) = fx.repo("ow-other").await;
    let (user, bearer) = fx.user("ow-u").await;
    fx.perm("ow-p", &repo, &user, &["read", "write"], &["**"], &[])
        .await;

    let r = fx.put_file(&repo, "f.txt", &bearer, b"v1").await;
    assert_eq!(r.status, StatusCode::CREATED, "first deploy: {}", r.body);
    let r = fx.put_file(&repo, "f.txt", &bearer, b"v2").await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "overwrite without delete: {}",
        r.body
    );

    fx.perm(
        "ow-p",
        &repo,
        &user,
        &["read", "write", "delete"],
        &["**"],
        &[],
    )
    .await;
    let r = fx.put_file(&repo, "f.txt", &bearer, b"v3").await;
    assert_eq!(
        r.status,
        StatusCode::CREATED,
        "overwrite with delete: {}",
        r.body
    );

    // An admin token restricted to another repository is no admin here.
    let admin = fx.admin.clone();
    let restricted = fx.token(&admin, None, Some(vec![other_id]));
    let r = fx.put_file(&repo, "f.txt", &restricted, b"v4").await;
    assert!(
        matches!(r.status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
        "restricted admin overwrite: {} {}",
        r.status,
        r.body
    );
    // The same admin, restricted to this repository, overwrites.
    let scoped_here = fx.token(&admin, None, Some(vec![repo_id]));
    let r = fx.put_file(&repo, "f.txt", &scoped_here, b"v5").await;
    assert_eq!(r.status, StatusCode::CREATED, "admin overwrite: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// Finding 4: build-info visibility
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn build_info_is_hidden_from_users_without_read_on_the_build() {
    let mut fx = fixture!();
    let (_, owner_bearer) = fx.user("bi-owner").await;
    let (_, other_bearer) = fx.user("bi-other").await;
    let build = fx.name("build");
    fx.publish_build(&build, "1", &owner_bearer).await;

    let listed = |r: &Reply| {
        r.body["builds"]
            .as_array()
            .map(|a| a.iter().any(|b| b["uri"] == format!("/{build}")))
            .unwrap_or(false)
    };

    let r = fx.get("/artifactory/api/build", &owner_bearer).await;
    assert!(listed(&r), "the creator lists its build: {}", r.body);
    let r = fx.get("/artifactory/api/build", &fx.admin_bearer).await;
    assert!(listed(&r), "the admin lists every build: {}", r.body);

    let r = fx.get("/artifactory/api/build", &other_bearer).await;
    assert!(
        !listed(&r),
        "another user does not: {} {}",
        r.status,
        r.body
    );
    // The list hides the build. Reading a specific run has a distinct
    // permission-denied contract (REQ-LATER-MISC-051).
    for (uri, status) in [
        (
            format!("/artifactory/api/build/{build}"),
            StatusCode::NOT_FOUND,
        ),
        (
            format!("/artifactory/api/build/{build}/1"),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let r = fx.get(&uri, &other_bearer).await;
        assert_eq!(r.status, status, "{uri}: {}", r.body);
        if status == StatusCode::FORBIDDEN {
            assert!(r.body["errors"][0]["message"]
                .as_str()
                .unwrap()
                .contains("not authorized to read build info"));
        }
        assert!(
            !r.body.to_string().contains("hunter2"),
            "no leak: {}",
            r.body
        );
    }
    let r = fx
        .get(&format!("/artifactory/api/build/{build}/1"), &owner_bearer)
        .await;
    assert_eq!(r.status, StatusCode::OK, "the creator reads it: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// Finding 3: token restriction and scopes bind ahead of admin
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn restricted_and_read_only_tokens_are_refused_instance_wide_and_write_apis() {
    let mut fx = fixture!();
    let (_, repo_id) = fx.repo("tk").await;
    let admin = fx.admin.clone();

    let r = fx
        .get("/artifactory/api/security/users", &fx.admin_bearer)
        .await;
    assert_eq!(r.status, StatusCode::OK, "unrestricted admin: {}", r.body);

    let restricted = fx.token(&admin, None, Some(vec![repo_id]));
    let r = fx.get("/artifactory/api/security/users", &restricted).await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "restricted admin, users: {}",
        r.body
    );
    let name = fx.name("tk-perm");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/v2/security/permissions/{name}"),
            &restricted,
            json!({ "name": name, "repo": { "repositories": ["ANY"],
                    "actions": { "users": { admin.username.clone(): ["read"] } } } }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "restricted admin, permissions: {}",
        r.body
    );
    let key = fx.name("tk-new");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/repositories/{key}"),
            &restricted,
            json!({ "key": key, "rclass": "local", "packageType": "generic" }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "restricted admin, repo create: {}",
        r.body
    );

    // A read-only token cannot delete even the caller's own build.
    let (owner, owner_bearer) = fx.user("tk-owner").await;
    let build = fx.name("tk-build");
    fx.publish_build(&build, "1", &owner_bearer).await;
    let read_only = fx.token(&owner, Some(&["read:artifacts"]), None);
    let uri = format!("/artifactory/api/build/{build}?buildNumbers=1&artifacts=0");
    let r = fx.send("DELETE", &uri, &read_only, &[], Vec::new()).await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "read-only build delete: {}",
        r.body
    );
    let r = fx
        .get(&format!("/artifactory/api/build/{build}/1"), &owner_bearer)
        .await;
    assert_eq!(r.status, StatusCode::OK, "the build survives: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// Delegated changes stay inside the original permission target.
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn delegated_permission_updates_preserve_the_target_and_token_scope() {
    let mut fx = fixture!();
    let (repo, repo_id) = fx.repo("delegate").await;
    let (manager, bearer) = fx.user("manager").await;
    let (reader, _) = fx.user("reader").await;
    let group = fx.name("managers");
    let group_id: Uuid =
        arsenal_store::query_scalar("INSERT INTO groups (name) VALUES ($1) RETURNING id")
            .bind(&group)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    arsenal_store::query("INSERT INTO user_group_members (user_id, group_id) VALUES ($1, $2)")
        .bind(manager.id)
        .bind(group_id)
        .execute(&fx.pool)
        .await
        .unwrap();
    let name = fx.name("delegated");
    let uri = format!("/artifactory/api/v2/security/permissions/{name}");
    let target = json!({
        "name": name,
        "repo": {
            "repositories": [repo], "include-patterns": ["public/**"], "exclude-patterns": ["public/private/**"],
            "actions": { "groups": { group.clone(): ["read", "manage"] } }
        },
        "build": { "repositories": ["ANY"], "actions": { "groups": { group.clone(): ["manage"] } } }
    });
    let r = fx.json("PUT", &uri, &bearer, target.clone()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = fx.json("PUT", &uri, &fx.admin_bearer, target.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    fx.perms.push(name);
    let mut allowed = target.clone();
    allowed["repo"]["actions"]["users"] = json!({reader.username.clone(): ["read"]});
    for limited in [
        fx.token(&manager, Some(&["read:artifacts"]), None),
        fx.token(&manager, None, Some(vec![repo_id])),
    ] {
        let r = fx.json("PUT", &uri, &limited, allowed.clone()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
    }
    let mut missing_section = allowed.clone();
    missing_section.as_object_mut().unwrap().remove("build");
    let r = fx.json("PUT", &uri, &bearer, missing_section).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    for (field, value) in [
        ("repositories", json!(["ANY"])),
        ("include-patterns", json!(["**"])),
        ("exclude-patterns", json!([])),
    ] {
        let mut wider = allowed.clone();
        wider["repo"][field] = value;
        let r = fx.json("PUT", &uri, &bearer, wider).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{field}");
    }
    for action in ["manage", "write"] {
        let mut wider = allowed.clone();
        wider["repo"]["actions"]["users"][&reader.username] = json!([action]);
        let r = fx.json("PUT", &uri, &bearer, wider).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{action}");
    }
    let stored = fx.get(&uri, &fx.admin_bearer).await;
    assert_eq!(stored.status, StatusCode::OK);
    assert_eq!(stored.body["repo"], target["repo"]);
    assert!(stored.body.get("build").is_some());
    let r = fx.json("PUT", &uri, &bearer, allowed.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        fx.get(&uri, &fx.admin_bearer).await.body["repo"],
        allowed["repo"]
    );
    arsenal_store::query("DELETE FROM groups WHERE id = $1")
        .bind(group_id)
        .execute(&fx.pool)
        .await
        .unwrap();
    fx.teardown().await;
}

// ===========================================================================
// R15: a repository-restricted token never widens what the user may read
// ===========================================================================

/// The repositories an AQL `items.find` over `key` reports to `bearer`.
async fn aql_hits(fx: &Fixture, key: &str, bearer: &str) -> usize {
    let q = format!(r#"items.find({{"repo":"{key}"}})"#);
    let r = fx
        .send(
            "POST",
            "/artifactory/api/search/aql",
            bearer,
            &[("content-type", "text/plain")],
            q.into_bytes(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "aql: {}", r.body);
    r.body["results"].as_array().map_or(0, Vec::len)
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn restricted_token_never_widens_aql_or_repository_reads() {
    let mut fx = fixture!();
    let (key, repo_id) = fx.repo("vis").await;
    let r = fx
        .put_file(&key, "secret/a.txt", &fx.admin_bearer, b"private")
        .await;
    assert!(r.status.is_success(), "seed file: {} {}", r.status, r.body);
    assert!(
        aql_hits(&fx, &key, &fx.admin_bearer).await > 0,
        "admin sees it"
    );

    // A token "restricted" to every repository (what `match_pattern:"*"`
    // resolves to) for a user with no grant on the private repository.
    let (outsider, _) = fx.user("vis-out").await;
    let wide = fx.token(&outsider, None, Some(vec![repo_id]));
    assert_eq!(
        aql_hits(&fx, &key, &wide).await,
        0,
        "AQL leaks a private repo"
    );
    let r = fx.get("/artifactory/api/repositories", &wide).await;
    assert!(
        !r.body.to_string().contains(&key),
        "repository list leaks {key}: {}",
        r.body
    );

    // A write-only grant is not a read grant.
    let (writer, _) = fx.user("vis-w").await;
    fx.perm("vis-w", &key, &writer, &["write"], &["**"], &[])
        .await;
    let w = fx.token(&writer, None, Some(vec![repo_id]));
    assert_eq!(
        aql_hits(&fx, &key, &w).await,
        0,
        "write grant reads via AQL"
    );

    // A read grant inside the token's list does read.
    let (reader, _) = fx.user("vis-r").await;
    fx.perm("vis-r", &key, &reader, &["read"], &["**"], &[])
        .await;
    let rd = fx.token(&reader, None, Some(vec![repo_id]));
    assert!(
        aql_hits(&fx, &key, &rd).await > 0,
        "read grant sees the repo"
    );
    // ...but not outside it.
    let elsewhere = fx.token(&reader, None, Some(vec![Uuid::new_v4()]));
    assert_eq!(aql_hits(&fx, &key, &elsewhere).await, 0, "token confines");

    fx.teardown().await;
}

// ===========================================================================
// R16: a revoked compat access token stays revoked until its own `exp`
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_revoked_long_lived_token_survives_the_revocation_janitor() {
    let fx = fixture!();
    let r = fx
        .send(
            "POST",
            "/access/api/v1/tokens",
            &fx.admin_bearer,
            &[("content-type", "application/x-www-form-urlencoded")],
            b"scope=applied-permissions/user&expires_in=0".to_vec(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "mint: {}", r.body);
    let id: Uuid = r.body["token_id"].as_str().unwrap().parse().unwrap();
    let bearer = r.body["access_token"].as_str().unwrap().to_string();
    // A one-year token, as minted from a password login.
    arsenal_store::query(
        "UPDATE compat_access_tokens SET expires_at = now() + interval '365 days' \
         WHERE token_id = $1",
    )
    .bind(id)
    .execute(&fx.pool)
    .await
    .unwrap();

    let r = fx
        .send(
            "DELETE",
            &format!("/access/api/v1/tokens/{id}"),
            &fx.admin_bearer,
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "revoke: {}", r.body);

    let kept: bool = arsenal_store::query_scalar(
        "SELECT expires_at > now() + interval '364 days' \
         FROM session_family_revocations WHERE family_id = $1",
    )
    .bind(id)
    .fetch_one(&fx.pool)
    .await
    .expect("revocation row");
    assert!(kept, "the revocation row ends before the token's exp");

    // The janitor (with no grace) must not prune it while the token lives.
    AuthService::cleanup_expired_refresh_token_jti(&fx.pool, chrono::Duration::zero())
        .await
        .unwrap();
    let still: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM session_family_revocations WHERE family_id = $1)",
    )
    .bind(id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert!(still, "the janitor pruned a live token's revocation");
    let r = fx.get("/access/api/v1/tokens", &bearer).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "revoked token: {}",
        r.body
    );

    let _ = arsenal_store::query("DELETE FROM session_family_revocations WHERE family_id = $1")
        .bind(id)
        .execute(&fx.pool)
        .await;
    fx.teardown().await;
}

// ===========================================================================
// R32: every revocation of a compat token family lasts until the token's `exp`
// ===========================================================================

/// A refreshable compat token minted by the admin for `username`, stretched to
/// a one-year `exp`: (token id, access JWT, refresh token).
async fn year_long_compat_token(fx: &Fixture, username: &str) -> (Uuid, String, String) {
    let r = fx
        .send(
            "POST",
            "/access/api/v1/tokens",
            &fx.admin_bearer,
            &[("content-type", "application/x-www-form-urlencoded")],
            format!(
                "username={username}&scope=applied-permissions/user&refreshable=true&expires_in=600"
            )
            .into_bytes(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "mint: {}", r.body);
    let id: Uuid = r.body["token_id"].as_str().unwrap().parse().unwrap();
    arsenal_store::query(
        "UPDATE compat_access_tokens SET expires_at = now() + interval '365 days' \
         WHERE token_id = $1",
    )
    .bind(id)
    .execute(&fx.pool)
    .await
    .unwrap();
    (
        id,
        r.body["access_token"].as_str().unwrap().to_string(),
        r.body["refresh_token"].as_str().unwrap().to_string(),
    )
}

async fn exchange_compat_refresh(fx: &Fixture, secret: &str) -> Reply {
    fx.send(
        "POST",
        "/access/api/v1/tokens",
        &fx.admin_bearer,
        &[("content-type", "application/x-www-form-urlencoded")],
        format!("grant_type=refresh_token&refresh_token={secret}").into_bytes(),
    )
    .await
}

/// The family's revocation row outlives the token's year, survives the
/// janitor, and the compat row is marked revoked.
async fn assert_revoked_until_exp(fx: &Fixture, id: Uuid, path: &str) {
    AuthService::cleanup_expired_refresh_token_jti(&fx.pool, chrono::Duration::zero())
        .await
        .unwrap();
    let kept: Option<bool> = arsenal_store::query_scalar(
        "SELECT expires_at > now() + interval '364 days' \
         FROM session_family_revocations WHERE family_id = $1",
    )
    .bind(id)
    .fetch_optional(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        kept,
        Some(true),
        "{path}: revocation ends before the token's exp"
    );
    let revoked: bool = arsenal_store::query_scalar(
        "SELECT revoked_at IS NOT NULL FROM compat_access_tokens WHERE token_id = $1",
    )
    .bind(id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert!(revoked, "{path}: compat row not marked revoked");
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn logout_and_refresh_replay_revoke_a_compat_token_until_its_exp() {
    let mut fx = fixture!();
    let (user, _) = fx.user("r32-u").await;

    // Native logout presenting the compat access JWT.
    let (id, bearer, _) = year_long_compat_token(&fx, &user.username).await;
    let r = fx
        .send("POST", "/api/v1/auth/logout", &bearer, &[], Vec::new())
        .await;
    assert!(r.status.is_success(), "logout: {} {}", r.status, r.body);
    assert_revoked_until_exp(&fx, id, "logout").await;
    let r = fx.get("/access/api/v1/tokens", &bearer).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "after logout: {}",
        r.body
    );

    // REQ-ACCESS-036 rotates opaque compat secrets into distinct families.
    // The consumed family stays revoked and replay cannot mint again.
    let (id2, previous, refresh_a) = year_long_compat_token(&fx, &user.username).await;
    let auth = AuthService::new(
        fx.pool.clone(),
        std::sync::Arc::new(fx.state.config.clone()),
    );
    assert!(auth.refresh_tokens(&refresh_a).await.is_err());
    let b = exchange_compat_refresh(&fx, &refresh_a).await;
    assert_eq!(b.status, StatusCode::OK);
    let id_b: Uuid = b.body["token_id"].as_str().unwrap().parse().unwrap();
    assert_ne!(id2, id_b);
    assert_revoked_until_exp(&fx, id2, "rotation").await;
    let c = exchange_compat_refresh(&fx, b.body["refresh_token"].as_str().unwrap()).await;
    assert_eq!(c.status, StatusCode::OK);
    let id_c: Uuid = c.body["token_id"].as_str().unwrap().parse().unwrap();
    assert_ne!(id_b, id_c);
    let replay = exchange_compat_refresh(&fx, &refresh_a).await;
    assert_eq!(replay.status, StatusCode::BAD_REQUEST);
    assert_revoked_until_exp(&fx, id2, "replay").await;
    for old in [previous.as_str(), b.body["access_token"].as_str().unwrap()] {
        assert_eq!(
            fx.get("/access/api/v1/tokens", old).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    let current = c.body["access_token"].as_str().unwrap();
    assert_eq!(
        fx.get("/access/api/v1/tokens", current).await.status,
        StatusCode::OK
    );

    for family in [id, id2, id_b, id_c] {
        let _ = arsenal_store::query("DELETE FROM session_family_revocations WHERE family_id = $1")
            .bind(family)
            .execute(&fx.pool)
            .await;
    }
    let _ = arsenal_store::query("DELETE FROM compat_access_tokens WHERE user_id = $1")
        .bind(user.id)
        .execute(&fx.pool)
        .await;
    fx.teardown().await;
}

// ===========================================================================
// R43: compat token revocation cannot shrink (B2) or get stuck (B3)
// ===========================================================================

async fn revoke_status(fx: &Fixture, id: Uuid) -> StatusCode {
    fx.send(
        "DELETE",
        &format!("/access/api/v1/tokens/{id}"),
        &fx.admin_bearer,
        &[],
        Vec::new(),
    )
    .await
    .status
}

async fn reference_of(fx: &Fixture, id: Uuid) -> Uuid {
    arsenal_store::query_scalar::<_, Option<Uuid>>(
        "SELECT reference_token_id FROM compat_access_tokens WHERE token_id = $1",
    )
    .bind(id)
    .fetch_one(&fx.pool)
    .await
    .unwrap()
    .expect("a reference token")
}

async fn reference_revoked(fx: &Fixture, reference: Uuid) -> bool {
    arsenal_store::query_scalar("SELECT revoked_at IS NOT NULL FROM api_tokens WHERE id = $1")
        .bind(reference)
        .fetch_one(&fx.pool)
        .await
        .unwrap()
}

/// A year-long compat token with a reference API token: (token id, reference id).
async fn year_long_reference_token(fx: &Fixture) -> (Uuid, Uuid) {
    let r = fx
        .send(
            "POST",
            "/access/api/v1/tokens",
            &fx.admin_bearer,
            &[("content-type", "application/x-www-form-urlencoded")],
            b"scope=applied-permissions/user&expires_in=600&include_reference_token=true".to_vec(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "mint: {}", r.body);
    let id: Uuid = r.body["token_id"].as_str().unwrap().parse().unwrap();
    arsenal_store::query(
        "UPDATE compat_access_tokens SET expires_at = now() + interval '365 days' \
         WHERE token_id = $1",
    )
    .bind(id)
    .execute(&fx.pool)
    .await
    .unwrap();
    (id, reference_of(fx, id).await)
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_short_native_revocation_row_is_stretched_to_the_compat_exp() {
    let fx = fixture!();
    let (id, _) = year_long_reference_token(&fx).await;
    // B2: a row with the native (session) horizon, as an earlier revocation
    // whose separate compat step failed would have left behind.
    arsenal_store::query(
        "INSERT INTO session_family_revocations (family_id, reason, expires_at) \
         VALUES ($1, 'logout', now() + interval '8 days')",
    )
    .bind(id)
    .execute(&fx.pool)
    .await
    .unwrap();
    assert_eq!(revoke_status(&fx, id).await, StatusCode::OK);
    assert_revoked_until_exp(&fx, id, "stretched").await;
    let _ = arsenal_store::query("DELETE FROM session_family_revocations WHERE family_id = $1")
        .bind(id)
        .execute(&fx.pool)
        .await;
    fx.teardown().await;
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_half_failed_compat_revocation_is_finished_by_a_repeated_delete() {
    let fx = fixture!();

    // Ordering 1: the reference API token was revoked, then the family step
    // failed. The token is still listed, and the DELETE finishes the job.
    let (id, reference) = year_long_reference_token(&fx).await;
    arsenal_store::query("UPDATE api_tokens SET revoked_at = now() WHERE id = $1")
        .bind(reference)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(revoke_status(&fx, id).await, StatusCode::OK, "finish 1");
    assert_revoked_until_exp(&fx, id, "reference first").await;

    // Ordering 2: the family revocation was recorded, `revoked_at` not set
    // and the reference not revoked (the old order failing half way).
    let (id2, reference2) = year_long_reference_token(&fx).await;
    arsenal_store::query(
        "INSERT INTO session_family_revocations (family_id, reason, expires_at) \
         VALUES ($1, 'logout', now() + interval '8 days')",
    )
    .bind(id2)
    .execute(&fx.pool)
    .await
    .unwrap();
    assert_eq!(revoke_status(&fx, id2).await, StatusCode::OK, "finish 2");
    assert_revoked_until_exp(&fx, id2, "family first").await;
    assert!(
        reference_revoked(&fx, reference2).await,
        "reference left live"
    );

    // A completed revocation is gone: a repeated DELETE is 404.
    assert!(reference_revoked(&fx, reference).await);
    assert_eq!(revoke_status(&fx, id).await, StatusCode::NOT_FOUND);
    assert_eq!(revoke_status(&fx, id2).await, StatusCode::NOT_FOUND);

    for family in [id, id2] {
        let _ = arsenal_store::query("DELETE FROM session_family_revocations WHERE family_id = $1")
            .bind(family)
            .execute(&fx.pool)
            .await;
    }
    fx.teardown().await;
}

// ===========================================================================
// R18: the highest-member npm `latest` is compat-only
// ===========================================================================

/// An `npm pack`-shaped tarball and the publish document `npm publish` sends.
fn npm_publish_doc(package: &str, version: &str) -> Value {
    use base64::Engine;
    let manifest = json!({ "name": package, "version": version, "main": "index.js" });
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    {
        let mut builder = tar::Builder::new(&mut gz);
        let manifest_bytes = manifest.to_string().into_bytes();
        for (path, body) in [
            ("package/package.json", manifest_bytes.as_slice()),
            ("package/index.js", b"module.exports = 1;\n".as_slice()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, path, body).unwrap();
        }
        builder.finish().unwrap();
    }
    gz.flush().unwrap();
    let tarball = gz.finish().unwrap();
    let filename = format!("{package}-{version}.tgz");
    json!({
        "_id": package,
        "name": package,
        "dist-tags": { "latest": version },
        "versions": { version: manifest },
        "_attachments": { filename: {
            "content_type": "application/octet-stream",
            "data": base64::engine::general_purpose::STANDARD.encode(&tarball),
            "length": tarball.len(),
        }},
    })
}

impl Fixture {
    /// A compat repository of `package_type` (members for a virtual).
    async fn npm_repo(&mut self, what: &str, rclass: &str, members: &[&str]) -> (String, Uuid) {
        let key = self.name(what);
        let mut config = json!({ "key": key, "rclass": rclass, "packageType": "npm" });
        if rclass == "virtual" {
            config["repositories"] = json!(members);
        }
        let r = self
            .json(
                "PUT",
                &format!("/artifactory/api/repositories/{key}"),
                &self.admin_bearer,
                config,
            )
            .await;
        assert!(
            r.status.is_success(),
            "create {key}: {} {}",
            r.status,
            r.body
        );
        self.repos.push(key.clone());
        let id: Uuid = arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
            .bind(&key)
            .fetch_one(&self.pool)
            .await
            .expect("repo id");
        (key, id)
    }

    async fn npm_latest(&self, uri: &str) -> String {
        let r = self.get(uri, &self.admin_bearer).await;
        assert_eq!(r.status, StatusCode::OK, "GET {uri}: {}", r.body);
        assert!(
            r.body["versions"]["1.0.0"].is_object() && r.body["versions"]["2.0.0"].is_object(),
            "GET {uri} lacks the union of versions: {}",
            r.body
        );
        r.body["dist-tags"]["latest"].as_str().unwrap().to_string()
    }
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn npm_virtual_latest_is_highest_only_for_compat_virtuals() {
    let mut fx = fixture!();
    let package = format!("cst-pkg-{}", fx.tag);
    let (first, _) = fx.npm_repo("npm-first", "local", &[]).await;
    let (second, _) = fx.npm_repo("npm-second", "local", &[]).await;
    for (repo, version) in [(&first, "1.0.0"), (&second, "2.0.0")] {
        let r = fx
            .json(
                "PUT",
                &format!("/artifactory/api/npm/{repo}/{package}"),
                &fx.admin_bearer,
                npm_publish_doc(&package, version),
            )
            .await;
        assert!(
            r.status.is_success(),
            "publish to {repo}: {} {}",
            r.status,
            r.body
        );
    }
    let members = [first.as_str(), second.as_str()];
    let (compat_virtual, _) = fx.npm_repo("npm-cv", "virtual", &members).await;
    let (native_virtual, native_id) = fx.npm_repo("npm-nv", "virtual", &members).await;
    // A virtual made through the native API has no compat row.
    arsenal_store::query("DELETE FROM compat_repo_config WHERE repository_id = $1")
        .bind(native_id)
        .execute(&fx.pool)
        .await
        .unwrap();

    // Compat virtual: the highest member `latest`, on both mounts.
    for uri in [
        format!("/artifactory/api/npm/{compat_virtual}/{package}"),
        format!("/npm/{compat_virtual}/{package}"),
    ] {
        assert_eq!(fx.npm_latest(&uri).await, "2.0.0", "{uri}");
    }
    // Native virtual: first member wins, whatever the mount.
    for uri in [
        format!("/npm/{native_virtual}/{package}"),
        format!("/artifactory/api/npm/{native_virtual}/{package}"),
    ] {
        assert_eq!(fx.npm_latest(&uri).await, "1.0.0", "{uri}");
    }

    // R34: a compat-only update of the native virtual gives it a compat row
    // but not highest-wins; only the explicit field turns it on.
    let update = |body: Value| {
        let uri = format!("/artifactory/api/repositories/{native_virtual}");
        let bearer = fx.admin_bearer.clone();
        let fx = &fx;
        async move {
            let r = fx.json("POST", &uri, &bearer, body).await;
            assert!(r.status.is_success(), "update: {} {}", r.status, r.body);
        }
    };
    update(json!({ "repoLayoutRef": "simple-default" })).await;
    let has_row: bool = arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_repo_config WHERE repository_id = $1)",
    )
    .bind(native_id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert!(has_row, "a compat-only field creates the compat row");
    let uri = format!("/npm/{native_virtual}/{package}");
    assert_eq!(
        fx.npm_latest(&uri).await,
        "1.0.0",
        "after a compat-only update"
    );
    update(json!({ "npmLatestHighestWins": true })).await;
    assert_eq!(
        fx.npm_latest(&uri).await,
        "2.0.0",
        "after the explicit field"
    );
    // And the compat virtual turns it off the same way.
    let r = fx
        .json(
            "POST",
            &format!("/artifactory/api/repositories/{compat_virtual}"),
            &fx.admin_bearer,
            json!({ "npmLatestHighestWins": false }),
        )
        .await;
    assert!(r.status.is_success(), "update: {} {}", r.status, r.body);
    let uri = format!("/npm/{compat_virtual}/{package}");
    assert_eq!(
        fx.npm_latest(&uri).await,
        "1.0.0",
        "compat virtual, field off"
    );
    fx.teardown().await;
}

async fn config_row(pool: &StorePool, repo_id: Uuid, key: &str) -> Option<String> {
    arsenal_store::query_scalar(
        "SELECT value FROM repository_config WHERE repository_id = $1 AND key = $2",
    )
    .bind(repo_id)
    .bind(key)
    .fetch_optional(pool)
    .await
    .unwrap()
}

/// R19: a partial compat update of a remote made through the native API
/// writes only what its body names. A description-only update keeps the
/// operator's TTL, the native negative-cache default and the `cache_only`
/// mode, and creates no compat row; a compat-only field creates the row;
/// `offline: false` is the only way back online.
#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn compat_update_of_a_native_remote_writes_only_what_it_names() {
    let mut fx = fixture!();
    let key = fx.name("native-remote");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/repositories/{key}"),
            &fx.admin_bearer,
            json!({ "key": key, "rclass": "remote", "packageType": "npm",
                    "url": "https://registry.npmjs.org" }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "create {key}: {} {}",
        r.status,
        r.body
    );
    fx.repos.push(key.clone());
    let id: Uuid = arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
        .bind(&key)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    // Make it look native: no compat row, an operator TTL, no negative TTL
    // row (native default), air-gapped.
    arsenal_store::query("DELETE FROM compat_repo_config WHERE repository_id = $1")
        .bind(id)
        .execute(&fx.pool)
        .await
        .unwrap();
    arsenal_store::query(
        "DELETE FROM repository_config WHERE repository_id = $1 AND key = 'negative_cache_ttl_secs'",
    )
    .bind(id)
    .execute(&fx.pool)
    .await
    .unwrap();
    arsenal_store::query(
        "UPDATE repository_config SET value = '600' WHERE repository_id = $1 AND key = 'cache_ttl_secs'",
    )
    .bind(id)
    .execute(&fx.pool)
    .await
    .unwrap();
    arsenal_store::query(
        "UPDATE repository_config SET value = 'cache_only' WHERE repository_id = $1 AND key = 'upstream_mode'",
    )
    .bind(id)
    .execute(&fx.pool)
    .await
    .unwrap();
    let has_row = |pool: StorePool| async move {
        arsenal_store::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM compat_repo_config WHERE repository_id = $1)",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let update = |body: Value| {
        let uri = format!("/artifactory/api/repositories/{key}");
        let fx = &fx;
        async move {
            let r = fx.json("POST", &uri, &fx.admin_bearer, body).await;
            assert_eq!(r.status, StatusCode::OK, "update: {}", r.body);
        }
    };

    update(json!({ "description": "only the description" })).await;
    assert_eq!(
        config_row(&fx.pool, id, "cache_ttl_secs").await.as_deref(),
        Some("600")
    );
    assert_eq!(
        config_row(&fx.pool, id, "negative_cache_ttl_secs").await,
        None
    );
    assert_eq!(
        config_row(&fx.pool, id, "upstream_mode").await.as_deref(),
        Some("cache_only")
    );
    assert!(
        !has_row(fx.pool.clone()).await,
        "description-only update created a compat row"
    );

    update(json!({ "missedRetrievalCachePeriodSecs": 60 })).await;
    assert_eq!(
        config_row(&fx.pool, id, "negative_cache_ttl_secs")
            .await
            .as_deref(),
        Some("60")
    );
    assert_eq!(
        config_row(&fx.pool, id, "cache_ttl_secs").await.as_deref(),
        Some("600")
    );
    assert!(
        !has_row(fx.pool.clone()).await,
        "a native-mapped field created a compat row"
    );

    update(json!({ "hardFail": true })).await;
    assert!(
        has_row(fx.pool.clone()).await,
        "a compat-only field must create the row"
    );
    assert_eq!(
        config_row(&fx.pool, id, "upstream_mode").await.as_deref(),
        Some("cache_only")
    );

    update(json!({ "offline": false })).await;
    assert_eq!(
        config_row(&fx.pool, id, "upstream_mode").await.as_deref(),
        Some("online")
    );
    fx.teardown().await;
}

// ===========================================================================
// R20 (items 6, 24 of the 2026-11-24b review): folder DELETE needs read +
// delete before the per-file retry; no existence oracle, no property wipe
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn folder_delete_on_a_private_repo_needs_read_and_delete() {
    let mut fx = fixture!();
    let (repo, repo_id) = fx.repo("fdp").await;
    arsenal_store::query("UPDATE repositories SET visibility = 'private' WHERE id = $1")
        .bind(repo_id)
        .execute(&fx.pool)
        .await
        .expect("make private");
    let admin = fx.admin_bearer.clone();
    let r = fx.put_file(&repo, "d/a.txt", &admin, b"seed").await;
    assert_eq!(r.status, StatusCode::CREATED, "seed: {}", r.body);
    let props = format!("/artifactory/api/storage/{repo}/d?properties=promoted=yes");
    let r = fx.send("PUT", &props, &admin, &[], Vec::new()).await;
    assert!(r.status.is_success(), "set props: {} {}", r.status, r.body);
    let read_props = format!("/artifactory/api/storage/{repo}/d?properties=promoted");

    let (_, outsider) = fx.user("fdp-out").await;
    let delete = |folder: &str| format!("/artifactory/{repo}/{folder}");
    let r = fx
        .send("DELETE", &delete("d"), &outsider, &[], Vec::new())
        .await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "no access, existing folder: {}",
        r.body
    );
    let r = fx
        .send("DELETE", &delete("nope"), &outsider, &[], Vec::new())
        .await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "no access, missing folder: {}",
        r.body
    );
    assert!(fx.exists(&repo, "d/a.txt").await, "nothing is deleted");
    let r = fx.get(&read_props, &admin).await;
    assert_eq!(r.status, StatusCode::OK, "properties survive: {}", r.body);

    // Read without delete: the caller knows the folder, so 403; still
    // nothing is deleted and the properties stay.
    let (reader, reader_bearer) = fx.user("fdp-r").await;
    fx.perm("fdp-rp", &repo, &reader, &["read"], &["**"], &[])
        .await;
    let r = fx
        .send("DELETE", &delete("d"), &reader_bearer, &[], Vec::new())
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "read only: {}", r.body);
    assert!(fx.exists(&repo, "d/a.txt").await, "nothing is deleted");
    let r = fx.get(&read_props, &admin).await;
    assert_eq!(r.status, StatusCode::OK, "properties survive: {}", r.body);

    // Read and delete: the folder and its properties go.
    let (deleter, deleter_bearer) = fx.user("fdp-d").await;
    fx.perm("fdp-dp", &repo, &deleter, &["read", "delete"], &["**"], &[])
        .await;
    let r = fx
        .send("DELETE", &delete("d"), &deleter_bearer, &[], Vec::new())
        .await;
    assert!(
        r.status.is_success(),
        "read + delete: {} {}",
        r.status,
        r.body
    );
    assert!(!fx.exists(&repo, "d/a.txt").await);

    fx.teardown().await;
}

// ===========================================================================
// R21 (item 7 of the 2026-11-24b review): copy/move resolve the caller and
// check read on the source and write on the destination before any lookup;
// "missing" and "forbidden" answer identically
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn copy_and_move_hide_what_the_caller_cannot_read_or_write() {
    let mut fx = fixture!();
    let (private, private_id) = fx.repo("cpp").await;
    arsenal_store::query("UPDATE repositories SET visibility = 'private' WHERE id = $1")
        .bind(private_id)
        .execute(&fx.pool)
        .await
        .expect("make private");
    let (open, _) = fx.repo("cpo").await;
    let (dest, _) = fx.repo("cpd").await;
    let admin = fx.admin_bearer.clone();
    for (repo, path) in [(&private, "w/a.txt"), (&open, "w/a.txt")] {
        let r = fx.put_file(repo, path, &admin, b"seed").await;
        assert_eq!(r.status, StatusCode::CREATED, "seed: {}", r.body);
    }
    // Compat repositories are private: the outsider reads `open` and `dest`
    // through a permission target, never `private`.
    let (outsider_user, outsider) = fx.user("cp-out").await;
    fx.perm("cp-or", &open, &outsider_user, &["read"], &["**"], &[])
        .await;
    fx.perm("cp-dr", &dest, &outsider_user, &["read"], &["**"], &[])
        .await;
    let copy = |op: &str, src: &str, to: &str| format!("/artifactory/api/{op}/{src}?to=/{to}");
    let nosuch = fx.name("nosuch");

    // An unreadable source answers exactly like a missing one, whatever the
    // target (no repository type, no target name, nothing copied).
    for op in ["copy", "move"] {
        let hidden = fx
            .send(
                "POST",
                &copy(
                    op,
                    &format!("{private}/w/a.txt"),
                    &format!("{nosuch}/a.txt"),
                ),
                &outsider,
                &[],
                Vec::new(),
            )
            .await;
        let missing = fx
            .send(
                "POST",
                &copy(op, &format!("{nosuch}/w/a.txt"), &format!("{nosuch}/a.txt")),
                &outsider,
                &[],
                Vec::new(),
            )
            .await;
        assert_eq!(
            hidden.status,
            StatusCode::NOT_FOUND,
            "{op} hidden src: {}",
            hidden.body
        );
        assert_eq!(missing.status, hidden.status, "{op}: {}", missing.body);
        let text = hidden.body.to_string();
        assert!(!text.contains(&nosuch), "{op} names no target: {text}");
    }
    assert!(fx.exists(&private, "w/a.txt").await);

    // A readable source and a target the caller cannot see: identical to a
    // missing target.
    let hidden = fx
        .send(
            "POST",
            &copy(
                "copy",
                &format!("{open}/w/a.txt"),
                &format!("{private}/x/a.txt"),
            ),
            &outsider,
            &[],
            Vec::new(),
        )
        .await;
    let missing = fx
        .send(
            "POST",
            &copy(
                "copy",
                &format!("{open}/w/a.txt"),
                &format!("{nosuch}/x/a.txt"),
            ),
            &outsider,
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(
        hidden.status,
        StatusCode::BAD_REQUEST,
        "hidden dst: {}",
        hidden.body
    );
    assert_eq!(
        missing.status, hidden.status,
        "missing dst: {}",
        missing.body
    );
    assert!(!fx.exists(&private, "x/a.txt").await);

    // A readable target without write: 403, nothing written, the source of a
    // move stays.
    let r = fx
        .send(
            "POST",
            &copy(
                "move",
                &format!("{open}/w/a.txt"),
                &format!("{dest}/x/a.txt"),
            ),
            &outsider,
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "no write: {}", r.body);
    assert!(!fx.exists(&dest, "x/a.txt").await);
    assert!(fx.exists(&open, "w/a.txt").await);

    // Anonymous: the private source is as missing as for the outsider.
    let r = fx
        .send(
            "POST",
            &copy(
                "copy",
                &format!("{private}/w/a.txt"),
                &format!("{dest}/a.txt"),
            ),
            "",
            &[],
            Vec::new(),
        )
        .await;
    assert!(
        matches!(r.status, StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED),
        "anonymous: {} {}",
        r.status,
        r.body
    );
    assert!(!r.body.to_string().contains("virtual"));

    // Read on the source and write on the target: the copy goes through.
    let (writer, writer_bearer) = fx.user("cp-w").await;
    fx.perm("cp-wp", &dest, &writer, &["read", "write"], &["**"], &[])
        .await;
    fx.perm("cp-wr", &open, &writer, &["read"], &["**"], &[])
        .await;
    let r = fx
        .send(
            "POST",
            &copy(
                "copy",
                &format!("{open}/w/a.txt"),
                &format!("{dest}/x/a.txt"),
            ),
            &writer_bearer,
            &[],
            Vec::new(),
        )
        .await;
    assert!(
        r.status.is_success(),
        "read + write: {} {}",
        r.status,
        r.body
    );
    assert!(fx.exists(&dest, "x/a.txt").await);

    fx.teardown().await;
}

// ===========================================================================
// R38 (B9): a move decides delete on every source file before anything is
// copied; read + write without delete is a clean 403 with nothing changed
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_move_without_delete_on_the_source_changes_nothing() {
    let mut fx = fixture!();
    let (src, _) = fx.repo("mvs").await;
    let (dst, _) = fx.repo("mvd").await;
    let admin = fx.admin_bearer.clone();
    for path in ["m/a.txt", "m/b.txt"] {
        let r = fx.put_file(&src, path, &admin, b"seed").await;
        assert_eq!(r.status, StatusCode::CREATED, "seed {path}: {}", r.body);
    }
    let (mover, bearer) = fx.user("mv-u").await;
    fx.perm("mv-sr", &src, &mover, &["read", "write"], &["**"], &[])
        .await;
    fx.perm("mv-dw", &dst, &mover, &["read", "write"], &["**"], &[])
        .await;
    let url = |dry: &str| format!("/artifactory/api/move/{src}/m?to=/{dst}/n{dry}");

    for dry in ["&dry=1", ""] {
        let r = fx.send("POST", &url(dry), &bearer, &[], Vec::new()).await;
        assert_eq!(
            r.status,
            StatusCode::FORBIDDEN,
            "move{dry} without delete: {}",
            r.body
        );
        let text = r.body.to_string();
        assert!(text.contains("delete"), "names the delete: {text}");
        assert!(text.contains("messages"), "messages shape: {text}");
    }
    for path in ["n/a.txt", "n/b.txt"] {
        assert!(!fx.exists(&dst, path).await, "nothing copied: {path}");
    }
    for path in ["m/a.txt", "m/b.txt"] {
        assert!(fx.exists(&src, path).await, "source stays: {path}");
    }
    // A copy needs no delete.
    let r = fx
        .send(
            "POST",
            &format!("/artifactory/api/copy/{src}/m?to=/{dst}/c"),
            &bearer,
            &[],
            Vec::new(),
        )
        .await;
    assert!(r.status.is_success(), "copy: {} {}", r.status, r.body);

    // With delete on the source the move goes through.
    fx.perm(
        "mv-sd",
        &src,
        &mover,
        &["read", "write", "delete"],
        &["**"],
        &[],
    )
    .await;
    let r = fx.send("POST", &url(""), &bearer, &[], Vec::new()).await;
    assert!(r.status.is_success(), "move: {} {}", r.status, r.body);
    assert!(fx.exists(&dst, "n/a.txt").await);
    assert!(!fx.exists(&src, "m/a.txt").await);

    fx.teardown().await;
}

// ===========================================================================
// R22 (item 8 of the 2026-11-24b review): a compat read through a virtual
// answers the virtual's curation and include/exclude patterns before any
// member is read
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn virtual_curation_and_patterns_hold_on_a_member_walk() {
    let mut fx = fixture!();
    let blocked = format!("cst-blk-{}", fx.tag);
    let allowed = format!("cst-ok-{}", fx.tag);
    let (first, _) = fx.npm_repo("vc-first", "local", &[]).await;
    let (second, _) = fx.npm_repo("vc-second", "local", &[]).await;
    for package in [&blocked, &allowed] {
        let r = fx
            .json(
                "PUT",
                &format!("/artifactory/api/npm/{first}/{package}"),
                &fx.admin_bearer,
                npm_publish_doc(package, "1.0.0"),
            )
            .await;
        assert!(r.status.is_success(), "publish {package}: {}", r.body);
    }
    // `second` serves none of the tarballs, so the compat layer walks the
    // members itself instead of handing the read to the native virtual.
    let r = fx
        .json(
            "POST",
            &format!("/artifactory/api/repositories/{second}"),
            &fx.admin_bearer,
            json!({ "includesPattern": "nothing/**" }),
        )
        .await;
    assert!(r.status.is_success(), "restrict {second}: {}", r.body);
    let (virt, virt_id) = fx
        .npm_repo("vc-virt", "virtual", &[first.as_str(), second.as_str()])
        .await;
    arsenal_store::query(
        "UPDATE repositories SET curation_enabled = true, curation_default_action = 'allow', \
         visibility = 'private' WHERE id = $1",
    )
    .bind(virt_id)
    .execute(&fx.pool)
    .await
    .expect("enable curation");
    arsenal_store::query(
        "INSERT INTO curation_rules (staging_repo_id, package_pattern, version_constraint, \
         architecture, action, priority, reason, created_by) \
         VALUES ($1, $2, '*', '*', 'block', 100, 'R22 test block', $3)",
    )
    .bind(virt_id)
    .bind(&blocked)
    .bind(fx.admin.id)
    .execute(&fx.pool)
    .await
    .expect("block rule");

    let tarball = |p: &str| format!("/artifactory/{virt}/{p}/-/{p}-1.0.0.tgz");
    let admin = fx.admin_bearer.clone();
    let r = fx.get(&tarball(&blocked), &admin).await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "virtual curation: {}",
        r.body
    );
    assert!(
        r.body.to_string().contains("curation_blocked"),
        "{}",
        r.body
    );
    let r = fx.get(&tarball(&allowed), &admin).await;
    assert_eq!(r.status, StatusCode::OK, "unblocked package: {}", r.body);

    // A caller who cannot read the virtual learns nothing of its curation.
    let (_, outsider) = fx.user("vc-out").await;
    let r = fx.get(&tarball(&blocked), &outsider).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "outsider: {}", r.body);

    // The virtual's own excludes hold on the member walk too.
    let r = fx
        .json(
            "POST",
            &format!("/artifactory/api/repositories/{virt}"),
            &admin,
            json!({ "excludesPattern": format!("{allowed}/**") }),
        )
        .await;
    assert!(r.status.is_success(), "exclude on {virt}: {}", r.body);
    let r = fx.get(&tarball(&allowed), &admin).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "virtual excludes: {}",
        r.body
    );

    arsenal_store::query("DELETE FROM curation_rules WHERE staging_repo_id = $1")
        .bind(virt_id)
        .execute(&fx.pool)
        .await
        .expect("drop rule");
    fx.teardown().await;
}

// ===========================================================================
// R23 (items 9, 10 of the 2026-11-24b review): token scope binds property
// writes, and a repository-restricted admin token sees only its own user's
// access tokens
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn property_writes_need_write_scope_and_restricted_admins_see_own_tokens() {
    let mut fx = fixture!();
    let (repo, repo_id) = fx.repo("r23").await;
    let admin = fx.admin_bearer.clone();
    let r = fx.put_file(&repo, "d/a.txt", &admin, b"seed").await;
    assert_eq!(r.status, StatusCode::CREATED, "seed: {}", r.body);

    // A user with read + annotate: a read-only token may not set or drop
    // properties, a write-scoped one may.
    let (user, _) = fx.user("r23-u").await;
    fx.perm("r23-p", &repo, &user, &["read", "annotate"], &["**"], &[])
        .await;
    let props = format!("/artifactory/api/storage/{repo}/d?properties=stage=qa&recursive=1");
    let read_only = fx.token(&user, Some(&["read:artifacts"]), None);
    for method in ["PUT", "DELETE"] {
        let uri = if method == "PUT" {
            props.clone()
        } else {
            format!("/artifactory/api/storage/{repo}/d?properties=stage&recursive=1")
        };
        let r = fx.send(method, &uri, &read_only, &[], Vec::new()).await;
        assert_eq!(
            r.status,
            StatusCode::FORBIDDEN,
            "read-only token, {method}: {}",
            r.body
        );
    }
    let read_props = format!("/artifactory/api/storage/{repo}/d/a.txt?properties=stage");
    let r = fx.get(&read_props, &admin).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "no property set: {}",
        r.body
    );
    let writer = fx.token(&user, Some(&["read:artifacts", "write:artifacts"]), None);
    let r = fx.send("PUT", &props, &writer, &[], Vec::new()).await;
    assert!(
        r.status.is_success(),
        "write token: {} {}",
        r.status,
        r.body
    );

    // A compat token of the plain user (minted for it by the admin: a token
    // caller may not mint a refreshable token for itself, R24), then a
    // repository-restricted admin token: it neither lists, reads nor revokes
    // that token.
    let r = fx
        .send(
            "POST",
            "/access/api/v1/tokens",
            &admin,
            &[("content-type", "application/x-www-form-urlencoded")],
            format!(
                "username={}&scope=applied-permissions/user&refreshable=true&expires_in=3600",
                user.username
            )
            .into_bytes(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "mint: {}", r.body);
    let id = r.body["token_id"].as_str().unwrap().to_string();
    let listed = |r: &Reply| {
        r.body["tokens"]
            .as_array()
            .is_some_and(|t| t.iter().any(|t| t["token_id"] == id.as_str()))
    };
    let admin_user = fx.admin.clone();
    let restricted = fx.token(&admin_user, None, Some(vec![repo_id]));
    let r = fx.get("/access/api/v1/tokens", &restricted).await;
    assert_eq!(r.status, StatusCode::OK, "restricted list: {}", r.body);
    assert!(!listed(&r), "a restricted admin lists another user's token");
    let one = format!("/access/api/v1/tokens/{id}");
    let r = fx.get(&one, &restricted).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "restricted read: {}",
        r.body
    );
    let r = fx.send("DELETE", &one, &restricted, &[], Vec::new()).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "restricted revoke: {}",
        r.body
    );
    let r = fx.get("/access/api/v1/tokens", &admin).await;
    assert!(listed(&r), "the unrestricted admin sees it: {}", r.body);
    let r = fx.send("DELETE", &one, &admin, &[], Vec::new()).await;
    assert_eq!(r.status, StatusCode::OK, "admin revoke: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// R24: a refreshable token never outlives the credential that minted it
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_self_minted_refresh_chain_cannot_outlive_the_callers_token() {
    let mut fx = fixture!();
    let (user, bearer) = fx.user("r24-u").await;
    let form = [("content-type", "application/x-www-form-urlencoded")];
    let auth = AuthService::new(
        fx.pool.clone(),
        std::sync::Arc::new(fx.state.config.clone()),
    );
    let exp = auth.validate_access_token(&bearer).unwrap().exp;
    let minted = fx
        .send(
            "POST",
            "/access/api/v1/tokens",
            &bearer,
            &form,
            b"scope=applied-permissions/user&refreshable=true&expires_in=86400".to_vec(),
        )
        .await;
    assert_eq!(minted.status, StatusCode::OK);
    // Rotation revokes the first access token, so validate its expiry before exchanging it.
    let first = minted.body["access_token"].as_str().unwrap();
    assert!(auth.validate_access_token(first).unwrap().exp <= exp);
    let rotated =
        exchange_compat_refresh(&fx, minted.body["refresh_token"].as_str().unwrap()).await;
    assert_eq!(rotated.status, StatusCode::OK);
    assert!(auth.validate_access_token(first).is_err());
    let current = rotated.body["access_token"].as_str().unwrap();
    assert!(auth.validate_access_token(current).unwrap().exp <= exp);
    for reply in [&minted, &rotated] {
        let id: Uuid = reply.body["token_id"].as_str().unwrap().parse().unwrap();
        let limit: chrono::DateTime<chrono::Utc> = arsenal_store::query_scalar(
            "SELECT cap_at FROM compat_access_tokens WHERE token_id = $1 AND user_id = $2",
        )
        .bind(id)
        .bind(user.id)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
        assert_eq!(limit.timestamp(), exp);
    }
    arsenal_store::query("UPDATE compat_access_tokens SET cap_at = $2 WHERE user_id = $1")
        .bind(user.id)
        .bind(chrono::Utc::now() - chrono::Duration::seconds(1))
        .execute(&fx.pool)
        .await
        .unwrap();
    let expired =
        exchange_compat_refresh(&fx, rotated.body["refresh_token"].as_str().unwrap()).await;
    assert_eq!(expired.status, StatusCode::BAD_REQUEST);

    // Without `refreshable` the same caller still mints (capped at its own exp).
    let r = fx
        .send(
            "POST",
            "/access/api/v1/tokens",
            &bearer,
            &form,
            b"scope=applied-permissions/user&expires_in=600".to_vec(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "plain self-mint: {}", r.body);
    assert!(r.body.get("refresh_token").is_none(), "{}", r.body);

    // An unscoped admin minting for the user may make it refreshable.
    let admin = fx.admin_bearer.clone();
    let r = fx
        .send(
            "POST",
            "/access/api/v1/tokens",
            &admin,
            &form,
            format!(
                "username={}&scope=applied-permissions/user&refreshable=true&expires_in=600",
                user.username
            )
            .into_bytes(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "admin for user: {}", r.body);
    assert!(r.body["refresh_token"]
        .as_str()
        .is_some_and(|t| !t.is_empty()));

    let _ = arsenal_store::query("DELETE FROM compat_access_tokens WHERE user_id = $1")
        .bind(user.id)
        .execute(&fx.pool)
        .await;
    fx.teardown().await;
}

// ===========================================================================
// R25: build promotion, visibility, token restriction and artifact deletes
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn build_changes_need_the_owner_and_deletes_stay_in_the_publishers_repos() {
    let mut fx = fixture!();
    let (mine, mine_id) = fx.repo("bp-mine").await;
    let (theirs, _) = fx.repo("bp-theirs").await;
    for (repo, path) in [(&mine, "g/a.jar"), (&theirs, "g/b.jar")] {
        let r = fx.put_file(repo, path, &fx.admin_bearer, b"jar").await;
        assert!(
            r.status.is_success(),
            "seed {repo}: {} {}",
            r.status,
            r.body
        );
    }
    let (owner, owner_bearer) = fx.user("bp-owner").await;
    fx.perm(
        "bp-owner",
        &mine,
        &owner,
        &["read", "write", "delete"],
        &["**"],
        &[],
    )
    .await;
    let build = fx.name("bp-build");
    let r = fx
        .json(
            "PUT",
            "/artifactory/api/build",
            &owner_bearer,
            json!({
                "name": build, "number": "1",
                "started": "2026-01-01T00:00:00.000+0000",
                "modules": [{ "id": "m", "artifacts": [
                    { "name": "a.jar", "path": "g/a.jar", "originalDeploymentRepo": mine,
                      "sha256": JAR_SHA256 },
                    { "name": "b.jar", "path": "g/b.jar", "originalDeploymentRepo": theirs,
                      "sha256": JAR_SHA256 },
                ]}],
            }),
        )
        .await;
    assert!(r.status.is_success(), "publish: {} {}", r.status, r.body);
    fx.builds.push(build.clone());

    // Item 20: a token restricted to `mine` reads nothing about `theirs`.
    let restricted = fx.token(&owner, None, Some(vec![mine_id]));
    let r = fx
        .get(&format!("/artifactory/api/build/{build}/1"), &restricted)
        .await;
    assert_eq!(r.status, StatusCode::OK, "restricted read: {}", r.body);
    let text = r.body.to_string();
    assert!(text.contains("a.jar") && !text.contains(&theirs), "{text}");

    // Item 19: a caller who cannot read the build gets the read's 404 on
    // publish, delete and promote, never a refusal naming it.
    let (_, other_bearer) = fx.user("bp-other").await;
    let r = fx
        .json(
            "PUT",
            "/artifactory/api/build",
            &other_bearer,
            json!({ "name": build, "number": "1",
                    "started": "2026-01-01T00:00:00.000+0000", "modules": [] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "publish over: {}", r.body);
    let uri = format!("/artifactory/api/build/{build}?buildNumbers=1&artifacts=0");
    let r = fx
        .send("DELETE", &uri, &other_bearer, &[], Vec::new())
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "delete: {}", r.body);

    // Item 12: a reader of the build who does not own it cannot promote,
    // with or without a target.
    let (reader, reader_bearer) = fx.user("bp-reader").await;
    let target = fx.name("bp-read");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/v2/security/permissions/{target}"),
            &fx.admin_bearer,
            json!({ "name": target, "build": {
                "repositories": ["artifactory-build-info"],
                "include-patterns": ["**"],
                "actions": { "users": { reader.username.clone(): ["read"] } } } }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "build target: {} {}",
        r.status,
        r.body
    );
    fx.perms.push(target);
    fx.perm(
        "bp-reader-w",
        &mine,
        &reader,
        &["read", "write"],
        &["**"],
        &[],
    )
    .await;
    let promote = format!("/artifactory/api/build/promote/{build}/1");
    for body in [
        json!({ "status": "stolen" }),
        json!({ "status": "stolen", "targetRepo": mine, "copy": true, "failFast": false }),
    ] {
        let r = fx.json("POST", &promote, &reader_bearer, body).await;
        assert_eq!(
            r.status,
            StatusCode::FORBIDDEN,
            "reader promote: {}",
            r.body
        );
    }

    // A promotion whose copies fail records no status.
    let r = fx
        .json(
            "POST",
            &promote,
            &owner_bearer,
            json!({ "status": "released", "targetRepo": theirs, "copy": true, "failFast": false }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "failed promote: {}",
        r.body
    );
    let r = fx
        .get(
            &format!("/artifactory/api/build/{build}/1"),
            &fx.admin_bearer,
        )
        .await;
    let text = r.body.to_string();
    assert!(
        !text.contains("released") && !text.contains("stolen"),
        "{text}"
    );

    // Item 22: the admin's delete follows the build only into repositories
    // the publisher could write.
    let uri = format!("/artifactory/api/build/{build}?buildNumbers=1&artifacts=1");
    let r = fx
        .send("DELETE", &uri, &fx.admin_bearer, &[], Vec::new())
        .await;
    assert_eq!(r.status, StatusCode::OK, "admin delete: {}", r.body);
    assert!(
        !fx.exists(&mine, "g/a.jar").await,
        "publisher's file deleted"
    );
    assert!(fx.exists(&theirs, "g/b.jar").await, "foreign file survives");

    fx.teardown().await;
}

/// SHA-256 of the bytes `jar`, the content the build tests deploy.
const JAR_SHA256: &str = "0163f1eea7894350060624d315234d40c508ab251ba121714e234503045faadd";

// ===========================================================================
// R37: build deletes need `delete` and the build's checksum; reads confine
// every non-admin
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn build_artifact_deletes_need_delete_and_a_matching_checksum() {
    let mut fx = fixture!();
    let (mine, _) = fx.repo("bd-mine").await;
    let (wonly, _) = fx.repo("bd-wonly").await;
    for (repo, path, data) in [
        (&mine, "g/a.jar", &b"jar"[..]),
        (&mine, "g/c.jar", &b"jar2"[..]),
        (&mine, "g/e.jar", &b"jar"[..]),
        (&wonly, "g/w.jar", &b"jar"[..]),
    ] {
        let r = fx.put_file(repo, path, &fx.admin_bearer, data).await;
        assert!(r.status.is_success(), "seed {repo}/{path}: {}", r.status);
    }
    let (owner, owner_bearer) = fx.user("bd-owner").await;
    fx.perm(
        "bd-mine",
        &mine,
        &owner,
        &["read", "write", "delete"],
        &["**"],
        &[],
    )
    .await;
    fx.perm("bd-wonly", &wonly, &owner, &["read", "write"], &["**"], &[])
        .await;
    let build = fx.name("bd-build");
    let r = fx
        .json(
            "PUT",
            "/artifactory/api/build",
            &owner_bearer,
            json!({
                "name": build, "number": "1",
                "started": "2026-01-01T00:00:00.000+0000",
                "modules": [{ "id": "m", "artifacts": [
                    // matches the stored file
                    { "name": "a.jar", "path": "g/a.jar", "originalDeploymentRepo": mine,
                      "sha256": JAR_SHA256 },
                    // the stored file has other content
                    { "name": "c.jar", "path": "g/c.jar", "originalDeploymentRepo": mine,
                      "sha256": JAR_SHA256 },
                    // the build-info records no checksum
                    { "name": "e.jar", "path": "g/e.jar", "originalDeploymentRepo": mine },
                    // the publisher may write here but not delete
                    { "name": "w.jar", "path": "g/w.jar", "originalDeploymentRepo": wonly,
                      "sha256": JAR_SHA256 },
                ]}],
            }),
        )
        .await;
    assert!(r.status.is_success(), "publish: {} {}", r.status, r.body);
    fx.builds.push(build.clone());

    let uri = format!("/artifactory/api/build/{build}?buildNumbers=1&artifacts=1");
    let r = fx
        .send("DELETE", &uri, &fx.admin_bearer, &[], Vec::new())
        .await;
    assert_eq!(r.status, StatusCode::OK, "admin delete: {}", r.body);
    assert!(!fx.exists(&mine, "g/a.jar").await, "matching file deleted");
    assert!(
        fx.exists(&mine, "g/c.jar").await,
        "re-deployed file survives"
    );
    assert!(
        fx.exists(&mine, "g/e.jar").await,
        "unchecksummed file survives"
    );
    assert!(
        fx.exists(&wonly, "g/w.jar").await,
        "write-only repo survives"
    );
    let text = r.body.to_string();
    assert!(text.contains("checksum differs"), "{text}");

    fx.teardown().await;
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn build_reads_confine_artifacts_for_every_non_admin() {
    let mut fx = fixture!();
    let (mine, _) = fx.repo("br-mine").await;
    let (hidden, _) = fx.repo("br-hidden").await;
    let (owner, owner_bearer) = fx.user("br-owner").await;
    for repo in [&mine, &hidden] {
        fx.perm(
            &format!("br-o-{repo}"),
            repo,
            &owner,
            &["read", "write"],
            &["**"],
            &[],
        )
        .await;
    }
    let build = fx.name("br-build");
    let r = fx
        .json(
            "PUT",
            "/artifactory/api/build",
            &owner_bearer,
            json!({
                "name": build, "number": "1",
                "started": "2026-01-01T00:00:00.000+0000",
                "modules": [{ "id": "m", "artifacts": [
                    { "name": "a.jar", "path": "g/a.jar", "originalDeploymentRepo": mine },
                    { "name": "h.jar", "path": "g/h.jar", "originalDeploymentRepo": hidden },
                ]}],
            }),
        )
        .await;
    assert!(r.status.is_success(), "publish: {} {}", r.status, r.body);
    fx.builds.push(build.clone());

    // A reader of the build with an unrestricted token, who may read `mine`
    // but not `hidden`, sees only `mine`'s artifacts.
    let (peer, peer_bearer) = fx.user("br-peer").await;
    let target = fx.name("br-build-read");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/v2/security/permissions/{target}"),
            &fx.admin_bearer,
            json!({ "name": target, "build": {
                "repositories": ["artifactory-build-info"],
                "include-patterns": ["**"],
                "actions": { "users": { peer.username.clone(): ["read"] } } } }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "build target: {} {}",
        r.status,
        r.body
    );
    fx.perms.push(target);
    fx.perm("br-peer", &mine, &peer, &["read"], &["**"], &[])
        .await;

    let uri = format!("/artifactory/api/build/{build}/1");
    let r = fx.get(&uri, &peer_bearer).await;
    assert_eq!(r.status, StatusCode::OK, "peer read: {}", r.body);
    let text = r.body.to_string();
    assert!(text.contains("a.jar"), "{text}");
    assert!(!text.contains("h.jar") && !text.contains(&hidden), "{text}");

    // The publisher reads both; the admin reads everything.
    for bearer in [&owner_bearer, &fx.admin_bearer] {
        let r = fx.get(&uri, bearer).await;
        let text = r.body.to_string();
        assert!(text.contains("a.jar") && text.contains("h.jar"), "{text}");
    }

    fx.teardown().await;
}

// ===========================================================================
// R26: AQL narrows in SQL without changing the answer, and bounds patterns
// ===========================================================================

/// `path/name` of every AQL hit for `query`, sorted.
async fn aql_names(fx: &Fixture, query: &str) -> Vec<String> {
    let r = fx
        .send(
            "POST",
            "/artifactory/api/search/aql",
            &fx.admin_bearer,
            &[("content-type", "text/plain")],
            query.as_bytes().to_vec(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "aql {query}: {}", r.body);
    let mut out: Vec<String> = r.body["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            format!(
                "{}/{}",
                i["path"].as_str().unwrap(),
                i["name"].as_str().unwrap()
            )
        })
        .collect();
    out.sort();
    out
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn aql_sql_filters_keep_the_in_memory_answer() {
    let mut fx = fixture!();
    let (key, _) = fx.repo("aqlp").await;
    for path in [
        "a.txt",
        "w/a.txt",
        "w/b_1.txt",
        "w/b%1.txt",
        "w/sub/d.txt",
        "v/a.bin",
    ] {
        let url_path = path.replace('%', "%25");
        let r = fx.put_file(&key, &url_path, &fx.admin_bearer, b"x").await;
        assert!(
            r.status.is_success(),
            "seed {path}: {} {}",
            r.status,
            r.body
        );
    }
    let q = |c: &str| format!(r#"items.find({{"repo":"{key}",{c}}})"#);
    assert_eq!(
        aql_names(&fx, &q(r#""path":"w","name":{"$match":"*.txt"}"#)).await,
        ["w/a.txt", "w/b%1.txt", "w/b_1.txt"]
    );
    // `_` and `%` are literals for `$eq` and `$match`.
    assert_eq!(
        aql_names(&fx, &q(r#""name":"b_1.txt""#)).await,
        ["w/b_1.txt"]
    );
    assert_eq!(
        aql_names(&fx, &q(r#""name":{"$match":"b%?.txt"}"#)).await,
        ["w/b%1.txt"]
    );
    assert_eq!(
        aql_names(&fx, &q(r#""path":".","name":{"$match":"?.*"}"#)).await,
        ["./a.txt"]
    );
    assert_eq!(
        aql_names(&fx, &q(r#""path":{"$match":"w*"},"name":"d.txt""#)).await,
        ["w/sub/d.txt"]
    );
    // Folders still come from every file when they may match.
    assert_eq!(
        aql_names(&fx, &q(r#""type":"folder","name":{"$match":"s*"}"#)).await,
        ["w/sub"]
    );

    let long = q(&format!(r#""name":{{"$match":"{}"}}"#, "*".repeat(2000)));
    let r = fx
        .send(
            "POST",
            "/artifactory/api/search/aql",
            &fx.admin_bearer,
            &[("content-type", "text/plain")],
            long.into_bytes(),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "long pattern: {}",
        r.body
    );

    fx.teardown().await;
}

// ===========================================================================
// R27: OCI properties never load an oversized blob
// ===========================================================================

/// A `config.digest` whose recorded size is over the cap is not read when the
/// `manifest.json` properties are derived: the size in `oci_blobs` is checked
/// before the blob is touched (review 2026-11-24b item 14).
#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn oci_properties_skip_a_config_blob_recorded_over_the_cap() {
    use arsenal_backend::storage::StorageLocation;

    let mut fx = fixture!();
    let key = fx.name("ocisz");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/repositories/{key}"),
            &fx.admin_bearer,
            json!({ "key": key, "rclass": "local", "packageType": "docker" }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "create {key}: {} {}",
        r.status,
        r.body
    );
    fx.repos.push(key.clone());
    let (repo_id, backend, path): (Uuid, String, String) = arsenal_store::query_as(
        "SELECT id, storage_backend, storage_path FROM repositories WHERE key = $1",
    )
    .bind(&key)
    .fetch_one(&fx.pool)
    .await
    .expect("repo");
    let storage = fx
        .state
        .storage_for_repo(&StorageLocation { backend, path })
        .expect("storage");

    let config = json!({ "os": "linux", "architecture": "amd64" }).to_string();
    let config_digest = format!("sha256:{}", "c".repeat(64));
    let config_key = format!("r27-test/{}", Uuid::new_v4());
    storage
        .put(&config_key, config.clone().into_bytes().into())
        .await
        .expect("put config");
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {
            "mediaType": "application/vnd.oci.image.config.v1+json",
            "digest": config_digest,
            "size": config.len(),
        },
        "layers": [],
    })
    .to_string();
    let manifest_digest = format!("sha256:{}", "d".repeat(64));
    let manifest_key = format!("oci-manifests/{manifest_digest}");
    storage
        .put(&manifest_key, manifest.clone().into_bytes().into())
        .await
        .expect("put manifest");
    arsenal_store::query(
        "INSERT INTO oci_tags (repository_id, name, tag, manifest_digest, manifest_content_type) \
         VALUES ($1, 'img', '1', $2, 'application/vnd.oci.image.manifest.v1+json')",
    )
    .bind(repo_id)
    .bind(&manifest_digest)
    .execute(&fx.pool)
    .await
    .expect("tag");
    // Recorded as 5 GiB: the config must not be loaded.
    arsenal_store::query(
        "INSERT INTO oci_blobs (repository_id, digest, size_bytes, storage_key) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(repo_id)
    .bind(&config_digest)
    .bind(5_i64 << 30)
    .bind(&config_key)
    .execute(&fx.pool)
    .await
    .expect("blob");

    let uri = format!("/artifactory/api/storage/{key}/img/1/manifest.json?properties");
    let r = fx.get(&uri, &fx.admin_bearer).await;
    assert_eq!(r.status, StatusCode::OK, "properties: {}", r.body);
    let props = &r.body["properties"];
    assert_eq!(props["docker.manifest"], json!(["1"]), "{}", r.body);
    assert!(
        props.get("docker.os").is_none(),
        "an oversized config was read: {}",
        r.body
    );

    // The true size is within the cap: the config is read.
    arsenal_store::query(
        "UPDATE oci_blobs SET size_bytes = $3 WHERE repository_id = $1 AND digest = $2",
    )
    .bind(repo_id)
    .bind(&config_digest)
    .bind(config.len() as i64)
    .execute(&fx.pool)
    .await
    .expect("resize");
    let r = fx.get(&uri, &fx.admin_bearer).await;
    assert_eq!(r.status, StatusCode::OK, "properties: {}", r.body);
    assert_eq!(
        r.body["properties"]["docker.os"],
        json!(["linux"]),
        "{}",
        r.body
    );

    let _ = storage.delete(&config_key).await;
    let _ = storage.delete(&manifest_key).await;
    fx.teardown().await;
}

// ===========================================================================
// R28 (items 17, 18 of the 2026-11-24b review): repository config reads for
// non-admins omit the upstream username and members they cannot read; a
// refused delete keeps the repository in its virtuals
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn config_reads_hide_upstream_user_and_unreadable_members_and_failed_deletes_keep_memberships(
) {
    let mut fx = fixture!();
    common::sso_support::ensure_sso_encryption_key();
    let (open, _) = fx.repo("r28-open").await;
    let (hidden, hidden_id) = fx.repo("r28-hidden").await;
    arsenal_store::query("UPDATE repositories SET visibility = 'private' WHERE id = $1")
        .bind(hidden_id)
        .execute(&fx.pool)
        .await
        .expect("make private");
    let admin = fx.admin_bearer.clone();

    let remote = fx.name("r28-remote");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/repositories/{remote}"),
            &admin,
            json!({
                "key": remote, "rclass": "remote", "packageType": "generic",
                "url": "https://example.invalid/generic/",
                "username": "upstream-bot", "password": "s3cret",
            }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "create remote: {} {}",
        r.status,
        r.body
    );
    fx.repos.push(remote.clone());

    let virt = fx.name("r28-virt");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/repositories/{virt}"),
            &admin,
            json!({
                "key": virt, "rclass": "virtual", "packageType": "generic",
                "repositories": [open, hidden],
            }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "create virtual: {} {}",
        r.status,
        r.body
    );
    fx.repos.push(virt.clone());

    let config = |key: &str| format!("/artifactory/api/repositories/{key}");
    let (reader_user, reader) = fx.user("r28-reader").await;
    for (what, key) in [("r28-pr", &remote), ("r28-pv", &virt), ("r28-po", &open)] {
        fx.perm(what, key, &reader_user, &["read"], &["**"], &[])
            .await;
    }

    // A plain reader: no upstream username, credentials only flagged, and
    // only the members it may read.
    let r = fx.get(&config(&remote), &reader).await;
    assert_eq!(r.status, StatusCode::OK, "reader remote: {}", r.body);
    assert_eq!(
        r.body["username"], "",
        "reader sees no username: {}",
        r.body
    );
    assert_ne!(r.body["password"], "s3cret");
    assert_ne!(r.body["password"], "", "credentials still flagged");
    let r = fx.get(&config(&virt), &reader).await;
    assert_eq!(r.status, StatusCode::OK, "reader virtual: {}", r.body);
    assert_eq!(r.body["repositories"], json!([open.clone()]), "{}", r.body);

    // The admin sees both.
    let r = fx.get(&config(&remote), &admin).await;
    assert_eq!(r.body["username"], "upstream-bot", "{}", r.body);
    let r = fx.get(&config(&virt), &admin).await;
    assert_eq!(
        r.body["repositories"],
        json!([open.clone(), hidden.clone()]),
        "{}",
        r.body
    );

    // An admin token without `delete:repositories` passes the compat admin
    // gate but the native delete refuses it: `hidden` stays a member.
    let narrow = fx.token(&fx.admin.clone(), Some(&["read:repositories"]), None);
    let r = fx
        .send("DELETE", &config(&hidden), &narrow, &[], Vec::new())
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "scoped delete: {}", r.body);
    let r = fx.get(&config(&virt), &admin).await;
    assert_eq!(
        r.body["repositories"],
        json!([open.clone(), hidden.clone()]),
        "a refused delete keeps the membership: {}",
        r.body
    );

    // A delete that goes through drops the membership.
    let r = fx
        .send("DELETE", &config(&hidden), &admin, &[], Vec::new())
        .await;
    assert!(r.status.is_success(), "delete: {} {}", r.status, r.body);
    let r = fx.get(&config(&virt), &admin).await;
    assert_eq!(r.body["repositories"], json!([open.clone()]), "{}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// R29: the compat password set goes through the native password change
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn compat_password_set_keeps_history_audit_and_sso_safeguards() {
    let mut fx = fixture!();
    let mut cfg = test_config();
    cfg.password_history_count = 2;
    fx.state = build_state_with_config(fx.pool.clone(), cfg);
    let admin = fx.admin_bearer.clone();
    let (user, _) = fx.user("r29-u").await;
    // The history check verifies against the current hash, so give the
    // seeded user a real one.
    let hash = AuthService::hash_password("Compat-R29-initial-5z")
        .await
        .unwrap();
    arsenal_store::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(hash)
        .bind(user.id)
        .execute(&fx.pool)
        .await
        .unwrap();
    let uri = format!("/artifactory/api/security/users/{}", user.username);
    let audits = |pool: StorePool, id: Uuid| async move {
        arsenal_store::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_log WHERE user_id = $1 AND action = 'PASSWORD_CHANGED'",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let email = |pool: StorePool, id: Uuid| async move {
        arsenal_store::query_scalar::<_, String>("SELECT email FROM users WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
    };

    let first = "Compat-R29-first-9x";
    let second = "Compat-R29-second-7y";
    for pw in [first, second] {
        let r = fx
            .json("POST", &uri, &admin, json!({ "password": pw }))
            .await;
        assert_eq!(r.status, StatusCode::OK, "set {pw}: {}", r.body);
    }
    // Both audit writes run in background tasks and may outlive the responses.
    let mut count = audits(fx.pool.clone(), user.id).await;
    for _ in 0..100 {
        if count >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        count = audits(fx.pool.clone(), user.id).await;
    }
    assert_eq!(count, 2);

    // Resending the current password is a no-op, not a history violation.
    let r = fx
        .json("POST", &uri, &admin, json!({ "password": second }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "same password: {}", r.body);
    assert_eq!(audits(fx.pool.clone(), user.id).await, 2);

    // Going back to a recent password is refused and writes nothing else.
    let before = email(fx.pool.clone(), user.id).await;
    let r = fx
        .json(
            "POST",
            &uri,
            &admin,
            json!({ "password": first, "email": "changed@compat.test" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "reuse: {}", r.body);
    assert_eq!(email(fx.pool.clone(), user.id).await, before);
    assert_eq!(audits(fx.pool.clone(), user.id).await, 2);

    // An SSO user has no local password and never gets one.
    let (sso, _) = fx.user("r29-sso").await;
    arsenal_store::query(
        "UPDATE users SET password_hash = NULL, auth_provider = 'oidc' WHERE id = $1",
    )
    .bind(sso.id)
    .execute(&fx.pool)
    .await
    .unwrap();
    let r = fx
        .json(
            "POST",
            &format!("/artifactory/api/security/users/{}", sso.username),
            &admin,
            json!({ "password": first }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "sso: {}", r.body);
    let hash: Option<String> =
        arsenal_store::query_scalar("SELECT password_hash FROM users WHERE id = $1")
            .bind(sso.id)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert!(hash.is_none());

    fx.teardown().await;
}

// ===========================================================================
// R30 (third review item 25): calculateMetadata needs a deploy's access
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn calculate_metadata_needs_write_on_the_repository() {
    let mut fx = fixture!();
    let key = fx.name("calc");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/repositories/{key}"),
            &fx.admin_bearer,
            json!({ "key": key, "rclass": "local", "packageType": "maven" }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "create maven repo: {} {}",
        r.status,
        r.body
    );
    fx.repos.push(key.clone());
    let (_, other_id) = fx.repo("calc-other").await;
    let (deployer, deployer_bearer) = fx.user("calc-dep").await;
    let (reader, reader_bearer) = fx.user("calc-read").await;
    fx.perm("calc-pd", &key, &deployer, &["read", "write"], &["**"], &[])
        .await;
    fx.perm("calc-pr", &key, &reader, &["read"], &["**"], &[])
        .await;
    let uri = format!("/artifactory/api/maven/calculateMetadata/{key}");
    let calc = |bearer: String| {
        let uri = uri.clone();
        let fx = &fx;
        async move { fx.send("POST", &uri, &bearer, &[], Vec::new()).await }
    };

    // A deployer without admin recalculates: the gate is `write`, not `admin`.
    let r = calc(deployer_bearer.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "deployer: {}", r.body);
    let r = calc(fx.admin_bearer.clone()).await;
    assert_eq!(r.status, StatusCode::OK, "admin: {}", r.body);

    // A read-only user is refused.
    let r = calc(reader_bearer).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "reader: {}", r.body);

    // A token restricted to another repository is refused, deployer or admin.
    let admin = fx.admin.clone();
    for (who, user) in [("deployer", &deployer), ("admin", &admin)] {
        let restricted = fx.token(user, None, Some(vec![other_id]));
        let r = calc(restricted).await;
        assert!(
            matches!(r.status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
            "{who} restricted to another repository: {} {}",
            r.status,
            r.body
        );
    }
    // A deployer token without a write scope is refused too.
    let read_scoped = fx.token(&deployer, Some(&["read:artifacts"]), None);
    let r = calc(read_scoped).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "read-scoped: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// R30 (third review P1): permission targets bind principals by id
// ===========================================================================

/// The user names target `name` lists in its `repo` section.
async fn target_users(fx: &Fixture, name: &str) -> Vec<String> {
    let r = fx
        .get(
            &format!("/artifactory/api/v2/security/permissions/{name}"),
            &fx.admin_bearer,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "GET target {name}: {}", r.body);
    r.body["repo"]["actions"]["users"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_principal_recreated_under_the_same_name_inherits_no_grant() {
    let mut fx = fixture!();
    let (repo, repo_id) = fx.repo("p1").await;
    arsenal_store::query("UPDATE repositories SET visibility = 'private' WHERE id = $1")
        .bind(repo_id)
        .execute(&fx.pool)
        .await
        .expect("make private");
    let admin = fx.admin_bearer.clone();
    let r = fx.put_file(&repo, "d/f.txt", &admin, b"seed").await;
    assert_eq!(r.status, StatusCode::CREATED, "seed: {}", r.body);

    let (old, old_bearer) = fx.user("p1-u").await;
    let (renamed, renamed_bearer) = fx.user("p1-r").await;
    fx.perm("p1-whole", &repo, &old, &["read"], &["**"], &[])
        .await;
    fx.perm("p1-path", &repo, &old, &["read", "write"], &["d/**"], &[])
        .await;
    fx.perm("p1-ren", &repo, &renamed, &["read"], &["**"], &[])
        .await;
    let whole = fx.name("p1-whole");
    let path = fx.name("p1-path");
    let ren = fx.name("p1-ren");
    let r = fx
        .get(&format!("/artifactory/{repo}/d/f.txt"), &old_bearer)
        .await;
    assert_eq!(r.status, StatusCode::OK, "granted read: {}", r.body);
    let r = fx.put_file(&repo, "d/g.txt", &old_bearer, b"x").await;
    assert_eq!(
        r.status,
        StatusCode::CREATED,
        "path grant write: {}",
        r.body
    );

    // Delete the user and create another one under the same name.
    arsenal_store::query("DELETE FROM users WHERE id = $1")
        .bind(old.id)
        .execute(&fx.pool)
        .await
        .expect("delete user");
    let again = seed_user(&fx.pool, &old.username, false).await;
    fx.users.push(again.id);
    let again_bearer = fx.token(&again, None, None);
    // Any target write resynchronises the materialised grants.
    fx.perm("p1-other", &repo, &renamed, &["read"], &["**"], &[])
        .await;

    assert!(target_users(&fx, &whole).await.is_empty(), "whole target");
    assert!(target_users(&fx, &path).await.is_empty(), "path target");
    let r = fx
        .get(&format!("/artifactory/{repo}/d/f.txt"), &again_bearer)
        .await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "re-created read: {}",
        r.body
    );
    let r = fx.put_file(&repo, "d/h.txt", &again_bearer, b"x").await;
    assert!(
        matches!(r.status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
        "re-created path write: {} {}",
        r.status,
        r.body
    );
    let r = fx
        .get(
            &format!(
                "/artifactory/api/v2/security/permissions/users/{}",
                again.username
            ),
            &admin,
        )
        .await;
    assert_eq!(r.body, json!([]), "user view of the re-created user");

    // A renamed principal keeps its grant under its new name.
    let new_name = format!("{}-new", renamed.username);
    arsenal_store::query("UPDATE users SET username = $2 WHERE id = $1")
        .bind(renamed.id)
        .bind(&new_name)
        .execute(&fx.pool)
        .await
        .expect("rename user");
    assert_eq!(
        target_users(&fx, &ren).await,
        std::slice::from_ref(&new_name)
    );
    let mut renamed_now = renamed.clone();
    renamed_now.username = new_name.clone();
    fx.perm("p1-other", &repo, &renamed_now, &["read"], &["**"], &[])
        .await;
    let r = fx
        .get(&format!("/artifactory/{repo}/d/f.txt"), &renamed_bearer)
        .await;
    assert_eq!(r.status, StatusCode::OK, "renamed read: {}", r.body);

    // Re-granting the re-created user by name binds the new identity.
    fx.perm("p1-whole", &repo, &again, &["read"], &["**"], &[])
        .await;
    assert_eq!(
        target_users(&fx, &whole).await,
        std::slice::from_ref(&again.username)
    );
    let r = fx
        .get(&format!("/artifactory/{repo}/d/f.txt"), &again_bearer)
        .await;
    assert_eq!(r.status, StatusCode::OK, "re-granted read: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// R31: the encrypted password never outlives or outranks its caller
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn encrypted_password_needs_the_password_and_dies_with_it() {
    let mut fx = fixture!();
    let admin = fx.admin_bearer.clone();
    let (user, jwt) = fx.user("r31-u").await;
    let password = "Compat-R31-initial-4q";
    let hash = AuthService::hash_password(password).await.unwrap();
    arsenal_store::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(hash)
        .bind(user.id)
        .execute(&fx.pool)
        .await
        .unwrap();
    let live = |pool: StorePool, id: Uuid| async move {
        arsenal_store::query_scalar::<_, i64>(
            "SELECT count(*) FROM api_tokens WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let basic = |user: &str, pw: &str| {
        use base64::Engine;
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pw}"))
        )
    };
    let encrypted = |authorization: String| {
        let state = fx.state.clone();
        async move {
            let resp = create_router(state)
                .oneshot(
                    Request::builder()
                        .uri("/artifactory/api/security/encryptedPassword")
                        .header("authorization", authorization)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), 1 << 16)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&bytes).into_owned())
        }
    };

    // A (1-hour) access JWT cannot turn itself into a never-expiring
    // credential: 403, and no token row is minted.
    let (status, body) = encrypted(format!("Bearer {jwt}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "jwt: {body}");
    assert_eq!(live(fx.pool.clone(), user.id).await, 0);

    // The password gets it, and it authenticates.
    let (status, value) = encrypted(basic(&user.username, password)).await;
    assert_eq!(status, StatusCode::OK, "password: {value}");
    let r = fx.get("/artifactory/api/system/version", &value).await;
    assert_eq!(r.status, StatusCode::OK, "encrypted works: {}", r.body);

    // Neither may the encrypted password (an API token) re-obtain itself.
    let (status, body) = encrypted(format!("Bearer {value}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "token: {body}");

    // A password change (compat set, through `change_password_inner`)
    // revokes it.
    let r = fx
        .json(
            "POST",
            &format!("/artifactory/api/security/users/{}", user.username),
            &admin,
            json!({ "password": "Compat-R31-changed-8w" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "set: {}", r.body);
    let r = fx.get("/artifactory/api/system/version", &value).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "after change: {}",
        r.body
    );

    // So does an admin reset: mint again with the new password, reset.
    let (status, value) = encrypted(basic(&user.username, "Compat-R31-changed-8w")).await;
    assert_eq!(status, StatusCode::OK, "password 2: {value}");
    let r = fx
        .send(
            "POST",
            &format!("/api/v1/users/{}/password/reset", user.id),
            &admin,
            &[],
            Vec::new(),
        )
        .await;
    assert!(r.status.is_success(), "reset: {} {}", r.status, r.body);
    let r = fx.get("/artifactory/api/system/version", &value).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "after reset: {}",
        r.body
    );
    assert_eq!(live(fx.pool.clone(), user.id).await, 0);

    fx.teardown().await;
}

// ===========================================================================
// R41: no encrypted password for a user without a local password
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn encrypted_password_needs_a_local_password_hash() {
    use arsenal_backend::api::middleware::auth::AuthExtension;
    use arsenal_backend::compat::system::issue_encrypted_password;

    let mut fx = fixture!();
    let tokens = |pool: StorePool, id: Uuid| async move {
        arsenal_store::query_scalar::<_, i64>("SELECT count(*) FROM api_tokens WHERE user_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    // An LDAP Basic passthrough login reaches the handler through
    // `From<User>`, as a password caller, whatever the local hash holds.
    for (what, provider, hash) in [
        ("r41-ldap", "ldap", Some("placeholder")),
        ("r41-ldap-null", "ldap", None),
        ("r41-null", "local", None),
        ("r41-empty", "local", Some("")),
    ] {
        let (user, _) = fx.user(what).await;
        let user: User = arsenal_store::query_as(
            "UPDATE users SET auth_provider = $1::auth_provider, password_hash = $2 \
             WHERE id = $3 RETURNING *",
        )
        .bind(provider)
        .bind(hash)
        .bind(user.id)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
        let err = issue_encrypted_password(&fx.state, &AuthExtension::from(user.clone()))
            .await
            .expect_err(what);
        assert_eq!(
            err.status,
            StatusCode::FORBIDDEN,
            "{what}: {:?}",
            err.messages
        );
        assert_eq!(tokens(fx.pool.clone(), user.id).await, 0, "{what}: no row");
    }

    // A local user with a password still gets the value, stable per hash.
    let (user, _) = fx.user("r41-local").await;
    let ext = AuthExtension::from(user.clone());
    let value = issue_encrypted_password(&fx.state, &ext).await.unwrap();
    assert_eq!(
        issue_encrypted_password(&fx.state, &ext).await.unwrap(),
        value
    );
    assert_eq!(tokens(fx.pool.clone(), user.id).await, 1);
    let r = fx.get("/artifactory/api/system/version", &value).await;
    assert_eq!(r.status, StatusCode::OK, "encrypted works: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// R45: an encrypted password issued before the user left local auth dies
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn encrypted_password_of_a_non_local_user_is_revoked() {
    use arsenal_backend::api::middleware::auth::AuthExtension;
    use arsenal_backend::compat::system::issue_encrypted_password;

    let mut fx = fixture!();
    let (user, _) = fx.user("r45-ldap").await;
    // Minted while the user still had a local password. Never presented
    // before the checks below, so no cached validation hides the row state.
    let value = issue_encrypted_password(&fx.state, &AuthExtension::from(user.clone()))
        .await
        .unwrap();
    let revoked = |pool: StorePool, id: Uuid| async move {
        arsenal_store::query_scalar::<_, bool>(
            "SELECT bool_and(revoked_at IS NOT NULL) FROM api_tokens \
             WHERE user_id = $1 AND name = 'artifactory-encrypted-password'",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    // The row as an upgrade from before R41/R45 finds it: live, on a user
    // the directory now owns.
    let relive = |pool: StorePool, id: Uuid| async move {
        arsenal_store::query("UPDATE api_tokens SET revoked_at = NULL WHERE user_id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    };

    // Switching the user to LDAP revokes it (the trigger), with no caller
    // having to remember.
    let ldap: User = arsenal_store::query_as(
        "UPDATE users SET auth_provider = 'ldap'::auth_provider WHERE id = $1 RETURNING *",
    )
    .bind(user.id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert!(revoked(fx.pool.clone(), user.id).await, "trigger");
    let r = fx.get("/artifactory/api/system/version", &value).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "trigger: {}", r.body);

    // And the refused request revokes it too.
    relive(fx.pool.clone(), user.id).await;
    let err = issue_encrypted_password(&fx.state, &AuthExtension::from(ldap))
        .await
        .expect_err("ldap user");
    assert_eq!(err.status, StatusCode::FORBIDDEN, "{:?}", err.messages);
    assert!(revoked(fx.pool.clone(), user.id).await, "403 path");
    let r = fx.get("/artifactory/api/system/version", &value).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "403 path: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// R33: AQL build criteria see only the builds the caller may read
// ===========================================================================

/// How many items `bearer` gets for `items.find` over `key` restricted to
/// the files of build `build`.
async fn aql_build_hits(fx: &Fixture, key: &str, build: &str, bearer: &str) -> usize {
    let q = format!(
        r#"items.find({{"repo":"{key}","artifact.module.build.name":{{"$match":"{build}*"}}}})"#
    );
    let r = fx
        .send(
            "POST",
            "/artifactory/api/search/aql",
            bearer,
            &[("content-type", "text/plain")],
            q.into_bytes(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "aql: {}", r.body);
    r.body["results"].as_array().map_or(0, Vec::len)
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn aql_build_criteria_skip_builds_the_caller_cannot_read() {
    let mut fx = fixture!();
    let (key, _) = fx.repo("aqlb").await;
    let data = b"built-by-someone-else";
    let r = fx.put_file(&key, "g/a.jar", &fx.admin_bearer, data).await;
    assert!(r.status.is_success(), "seed: {} {}", r.status, r.body);
    let sha256 = {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(data))
    };
    let build = fx.name("aqlb-build");
    let r = fx
        .json(
            "PUT",
            "/artifactory/api/build",
            &fx.admin_bearer,
            json!({
                "name": build, "number": "1",
                "started": "2026-01-01T00:00:00.000+0000",
                "modules": [{ "id": "m", "artifacts": [
                    { "name": "a.jar", "path": "g/a.jar", "sha256": sha256,
                      "originalDeploymentRepo": key },
                ]}],
            }),
        )
        .await;
    assert!(r.status.is_success(), "publish: {} {}", r.status, r.body);
    fx.builds.push(build.clone());
    assert_eq!(
        aql_build_hits(&fx, &key, &build, &fx.admin_bearer).await,
        1,
        "the admin matches the build's file"
    );

    // A reader of the repository without the build permission.
    let (reader, reader_bearer) = fx.user("aqlb-reader").await;
    fx.perm("aqlb-reader", &key, &reader, &["read"], &["**"], &[])
        .await;
    assert!(
        aql_hits(&fx, &key, &reader_bearer).await > 0,
        "the reader reads the repository"
    );
    assert_eq!(
        aql_build_hits(&fx, &key, &build, &reader_bearer).await,
        0,
        "an invisible build matches nothing"
    );

    // The build section's read makes it visible.
    let target = fx.name("aqlb-build-read");
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/v2/security/permissions/{target}"),
            &fx.admin_bearer,
            json!({ "name": target, "build": {
                "repositories": ["artifactory-build-info"],
                "include-patterns": [format!("{build}/**")],
                "actions": { "users": { reader.username.clone(): ["read"] } } } }),
        )
        .await;
    assert!(
        r.status.is_success(),
        "build target: {} {}",
        r.status,
        r.body
    );
    fx.perms.push(target);
    assert_eq!(
        aql_build_hits(&fx, &key, &build, &reader_bearer).await,
        1,
        "a build read grant matches"
    );

    fx.teardown().await;
}

// ===========================================================================
// R39 (review B10): a target naming an unknown principal is a 400
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_target_naming_an_unknown_principal_is_refused_and_not_written() {
    let mut fx = fixture!();
    let (repo, _) = fx.repo("r39").await;
    let (known, _) = fx.user("r39-u").await;
    let target = fx.name("r39-t");
    let uri = format!("/artifactory/api/v2/security/permissions/{target}");
    let ghost = fx.name("r39-ghost");
    let put = |actions: Value| json!({ "name": target, "repo": { "repositories": [repo], "actions": actions } });
    let bodies = [
        (
            put(json!({ "users": { known.username.clone(): ["read"], ghost.clone(): ["read"] } })),
            format!("User '{ghost}' does not exist"),
        ),
        (
            put(json!({ "users": { known.username.clone(): ["read"] },
                        "groups": { ghost.clone(): ["read"] } })),
            format!("Group '{ghost}' does not exist"),
        ),
    ];
    for method in ["POST", "PUT"] {
        for (body, message) in &bodies {
            let r = fx.json(method, &uri, &fx.admin_bearer, body.clone()).await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{method}: {}", r.body);
            assert!(
                r.body.to_string().contains(message.as_str()),
                "{method}: {}",
                r.body
            );
            let r = fx.get(&uri, &fx.admin_bearer).await;
            assert_eq!(
                r.status,
                StatusCode::NOT_FOUND,
                "{method} wrote: {}",
                r.body
            );
        }
    }
    // The same body with only known principals is written.
    let r = fx
        .json(
            "PUT",
            &uri,
            &fx.admin_bearer,
            put(json!({ "users": { known.username.clone(): ["read"] } })),
        )
        .await;
    assert!(r.status.is_success(), "known: {} {}", r.status, r.body);
    fx.perms.push(target.clone());
    assert_eq!(target_users(&fx, &target).await, [known.username.as_str()]);

    fx.teardown().await;
}

// ===========================================================================
// R40 (B11 of the 2026-11-25 review): on an internal repository a
// path-scoped target's patterns bound changes, not reads
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn internal_repo_reads_ignore_path_excludes_but_changes_do_not() {
    let mut fx = fixture!();
    let (repo, repo_id) = fx.repo("ir").await;
    arsenal_store::query("UPDATE repositories SET visibility = 'internal' WHERE id = $1")
        .bind(repo_id)
        .execute(&fx.pool)
        .await
        .expect("make the repository internal");
    let admin = fx.admin_bearer.clone();
    for path in ["a/in.txt", "a/secret/x.txt", "b/out.txt"] {
        let r = fx.put_file(&repo, path, &admin, b"seed").await;
        assert_eq!(r.status, StatusCode::CREATED, "seed {path}: {}", r.body);
    }
    let (user, bearer) = fx.user("ir-u").await;
    fx.perm(
        "ir-p",
        &repo,
        &user,
        &["read", "write", "delete"],
        &["a/**"],
        &["a/secret/**"],
    )
    .await;

    // Reads: any logged-in user reads every path of an internal repository,
    // excluded and outside the include alike (the native visibility rule).
    for path in ["a/in.txt", "a/secret/x.txt", "b/out.txt"] {
        let r = fx
            .get(&format!("/artifactory/{repo}/{path}"), &bearer)
            .await;
        assert_eq!(r.status, StatusCode::OK, "read {path}: {}", r.body);
    }
    // A copy out of the repository reads the excluded file too.
    let (dst, _) = fx.repo("ir-dst").await;
    fx.perm("ir-dw", &dst, &user, &["read", "write"], &["**"], &[])
        .await;
    let r = fx
        .send(
            "POST",
            &format!("/artifactory/api/copy/{repo}/a/secret?to=/{dst}/s"),
            &bearer,
            &[],
            Vec::new(),
        )
        .await;
    assert!(r.status.is_success(), "copy: {} {}", r.status, r.body);
    assert!(fx.exists(&dst, "s/x.txt").await);

    // Changes: the patterns still hold.
    let r = fx.put_file(&repo, "a/secret/new.txt", &bearer, b"x").await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "excluded write: {}",
        r.body
    );
    assert!(!fx.exists(&repo, "a/secret/new.txt").await);
    let r = fx.put_file(&repo, "b/new.txt", &bearer, b"x").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "outside write: {}", r.body);
    let r = fx
        .send(
            "DELETE",
            &format!("/artifactory/{repo}/a"),
            &bearer,
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "folder delete over an excluded file: {}",
        r.body
    );
    assert!(fx.exists(&repo, "a/secret/x.txt").await);
    assert!(fx.exists(&repo, "a/in.txt").await, "nothing is deleted");
    let r = fx.put_file(&repo, "a/new.txt", &bearer, b"x").await;
    assert_eq!(r.status, StatusCode::CREATED, "granted write: {}", r.body);

    fx.teardown().await;
}

// ===========================================================================
// R46: revocations reach the token cache; a revoked compat token never refreshes
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_revoked_encrypted_password_is_not_served_from_the_token_cache() {
    use arsenal_backend::api::middleware::auth::AuthExtension;
    use arsenal_backend::compat::system::{issue_encrypted_password, revoke_encrypted_passwords};

    let mut fx = fixture!();
    let (user, _) = fx.user("r46-cache").await;
    let value = issue_encrypted_password(&fx.state, &AuthExtension::from(user.clone()))
        .await
        .unwrap();
    let row: Uuid = arsenal_store::query_scalar(
        "SELECT id FROM api_tokens WHERE user_id = $1 AND name = 'artifactory-encrypted-password'",
    )
    .bind(user.id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();

    // The revoke reports exactly the live rows it revoked, and nothing twice.
    let mut conn = fx.pool.acquire().await.unwrap();
    assert_eq!(
        revoke_encrypted_passwords(&mut conn, user.id)
            .await
            .unwrap(),
        vec![row]
    );
    assert!(revoke_encrypted_passwords(&mut conn, user.id)
        .await
        .unwrap()
        .is_empty());
    drop(conn);

    // A pre-upgrade state: the user is LDAP (the trigger revokes), the row
    // is live again, and a request caches its validation.
    let ldap: User = arsenal_store::query_as(
        "UPDATE users SET auth_provider = 'ldap'::auth_provider WHERE id = $1 RETURNING *",
    )
    .bind(user.id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    arsenal_store::query("UPDATE api_tokens SET revoked_at = NULL WHERE id = $1")
        .bind(row)
        .execute(&fx.pool)
        .await
        .unwrap();
    let r = fx.get("/artifactory/api/system/version", &value).await;
    assert_eq!(r.status, StatusCode::OK, "cached: {}", r.body);

    // The refused request revokes it, and the cached validation dies with it.
    let err = issue_encrypted_password(&fx.state, &AuthExtension::from(ldap))
        .await
        .expect_err("ldap user");
    assert_eq!(err.status, StatusCode::FORBIDDEN, "{:?}", err.messages);
    let r = fx.get("/artifactory/api/system/version", &value).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "after 403: {}", r.body);

    fx.teardown().await;
}

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn a_revoked_compat_token_is_neither_stretched_nor_refreshed() {
    let mut fx = fixture!();
    let (user, _) = fx.user("r46-refresh").await;
    let (id, _, refresh) = year_long_compat_token(&fx, &user.username).await;
    // Only the compat row says revoked (the native family is still live), so
    // the compat check is the one that must refuse.
    arsenal_store::query(
        "UPDATE compat_access_tokens SET revoked_at = now(), expires_at = now() \
         WHERE token_id = $1",
    )
    .bind(id)
    .execute(&fx.pool)
    .await
    .unwrap();
    let r = fx
        .send(
            "POST",
            "/access/api/v1/tokens",
            &fx.admin_bearer,
            &[("content-type", "application/x-www-form-urlencoded")],
            format!("grant_type=refresh_token&refresh_token={refresh}").into_bytes(),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "refresh: {}", r.body);
    let stretched: bool = arsenal_store::query_scalar(
        "SELECT expires_at > now() FROM compat_access_tokens WHERE token_id = $1",
    )
    .bind(id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert!(!stretched, "revoked row was stretched");

    fx.teardown().await;
}

// ===========================================================================
// Wave lifecycle review, finding 1: archive entries need read on the archive
// ===========================================================================

/// `GET uri` without any credential.
async fn anon_get(fx: &Fixture, uri: &str) -> Reply {
    let resp = create_router(fx.state.clone())
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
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

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn archive_entries_need_read_on_the_archive_path() {
    let mut fx = fixture!();
    let (repo, repo_id) = fx.repo("ae").await;
    arsenal_store::query("UPDATE repositories SET visibility = 'private' WHERE id = $1")
        .bind(repo_id)
        .execute(&fx.pool)
        .await
        .expect("make private");
    let admin = fx.admin_bearer.clone();
    let zip = zip_of(&[("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n")]);
    for path in ["a/x.jar", "b/x.jar"] {
        let r = fx.put_file(&repo, path, &admin, &zip).await;
        assert_eq!(r.status, StatusCode::CREATED, "seed {path}: {}", r.body);
    }
    let entry = |dir: &str| format!("/artifactory/{repo}/{dir}/x.jar!/META-INF/MANIFEST.MF");

    let r = fx.get(&entry("a"), &admin).await;
    assert_eq!(r.status, StatusCode::OK, "admin: {}", r.body);
    assert_eq!(r.body, Value::String("Manifest-Version: 1.0\n".into()));

    let r = anon_get(&fx, &entry("a")).await;
    assert!(
        matches!(r.status, StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND),
        "anonymous on a private repository: {} {}",
        r.status,
        r.body
    );
    assert!(!r.body.to_string().contains("Manifest-Version"));

    let (_, outsider) = fx.user("ae-out").await;
    let r = fx.get(&entry("a"), &outsider).await;
    assert!(!r.status.is_success(), "no grant: {} {}", r.status, r.body);
    assert!(!r.body.to_string().contains("Manifest-Version"));

    // A grant on a/** reads entries under a/, not under b/.
    let (scoped, scoped_bearer) = fx.user("ae-a").await;
    fx.perm("ae-ap", &repo, &scoped, &["read"], &["a/**"], &[])
        .await;
    let r = fx.get(&entry("a"), &scoped_bearer).await;
    assert_eq!(r.status, StatusCode::OK, "inside the grant: {}", r.body);
    let r = fx.get(&entry("b"), &scoped_bearer).await;
    assert!(
        !r.status.is_success(),
        "outside the grant: {} {}",
        r.status,
        r.body
    );
    assert!(!r.body.to_string().contains("Manifest-Version"));

    fx.teardown().await;
}

// ===========================================================================
// Wave lifecycle review, findings 2 and 4: bundle writes need write/delete on
// the bundle repository and on every repository they place files in
// ===========================================================================

const RB: &str = "/lifecycle/api/v2/release_bundle";

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn bundle_writes_need_permission_on_bundle_and_target_repositories() {
    let mut fx = fixture!();
    let admin = fx.admin_bearer.clone();
    let project = format!("lc{}", fx.tag);
    let r = fx
        .json(
            "POST",
            "/access/api/v1/projects",
            &admin,
            json!({ "project_key": project, "display_name": project }),
        )
        .await;
    assert!(r.status.is_success(), "project: {} {}", r.status, r.body);
    let bundles = format!("{project}-release-bundles-v2");
    let q = format!("?project={project}");

    let (src, _) = fx.repo("rbs").await;
    let (dst, _) = fx.repo("rbd").await;
    let r = fx.put_file(&src, "app/a.txt", &admin, b"bundle me").await;
    assert_eq!(r.status, StatusCode::CREATED, "seed: {}", r.body);
    let create = |version: &str| {
        json!({
            "release_bundle_name": "rb",
            "release_bundle_version": version,
            "source_type": "artifacts",
            "source": { "artifacts": [{ "path": format!("{src}/app/a.txt") }] },
        })
    };

    // A reader of the source cannot create a bundle (the project's bundle
    // repository does not exist yet, so only an admin may cause it).
    let (reader, reader_bearer) = fx.user("rb-r").await;
    fx.perm("rb-rs", &src, &reader, &["read"], &["**"], &[])
        .await;
    let r = fx
        .json("POST", &format!("{RB}{q}"), &reader_bearer, create("0"))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "reader create: {}", r.body);

    let r = fx
        .json("POST", &format!("{RB}{q}"), &admin, create("1"))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "admin create: {}", r.body);
    fx.repos.push(bundles.clone());

    // Copy into dst: refused without write on dst, nothing placed.
    let copy = format!("{RB}/records/rb/1/copy{q}");
    let body = json!({ "target_repositories": [dst] });
    fx.perm("rb-rb", &bundles, &reader, &["read"], &["**"], &[])
        .await;
    let r = fx.json("POST", &copy, &reader_bearer, body.clone()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "copy no write: {}", r.body);
    assert!(!fx.exists(&dst, "app/a.txt").await, "nothing copied");
    fx.perm("rb-rd", &dst, &reader, &["read", "write"], &["**"], &[])
        .await;
    let r = fx.json("POST", &copy, &reader_bearer, body).await;
    assert_eq!(r.status, StatusCode::OK, "copy with write: {}", r.body);
    assert!(fx.exists(&dst, "app/a.txt").await, "copied");

    // Tag and delete need write/delete on the bundle repository.
    let tag = format!("{RB}/records/rb/1/tag{q}");
    let r = fx
        .json("PUT", &tag, &reader_bearer, json!({ "tag": "t" }))
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "reader tag: {}", r.body);
    let version = format!("{RB}/records/rb/1{q}");
    let r = fx
        .send("DELETE", &version, &reader_bearer, &[], Vec::new())
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "reader delete: {}", r.body);
    let r = fx.get(&version, &admin).await;
    assert_eq!(r.status, StatusCode::OK, "version survives: {}", r.body);

    // The UI permissions answer the same decision.
    let perms = format!("{RB}/internal/permissions/rb{q}");
    let r = fx.get(&perms, &reader_bearer).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["create"], false, "{}", r.body);
    assert_eq!(r.body["delete"], false, "{}", r.body);
    let r = fx.get(&perms, &admin).await;
    assert_eq!(r.body["delete"], true, "{}", r.body);

    // Finding 7: a bundle repository is never a replication target.
    let r = fx
        .json(
            "PUT",
            &format!("/artifactory/api/replications/{src}"),
            &admin,
            json!({ "url": format!("http://localhost/artifactory/{bundles}"), "username": "x" }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "bundle target: {}",
        r.body
    );

    let r = fx.send("DELETE", &version, &admin, &[], Vec::new()).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "admin delete: {}", r.body);
    fx.send(
        "DELETE",
        &format!("/access/api/v1/projects/{project}"),
        &admin,
        &[],
        Vec::new(),
    )
    .await;
    fx.teardown().await;
}

// ===========================================================================
// Merge review finding 6: the formats JVM APIs honour a token's repository
// restriction like every other compat handler (`compat::auth::may_access_repo`)
// ===========================================================================

#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn formats_jvm_apis_bind_the_token_repository_restriction() {
    let mut fx = fixture!();
    let (here, there) = (fx.name("fj-here"), fx.name("fj-there"));
    let admin = fx.admin_bearer.clone();
    for key in [&here, &there] {
        let r = fx
            .json(
                "PUT",
                &format!("/artifactory/api/repositories/{key}"),
                &admin,
                json!({ "key": key, "rclass": "local", "packageType": "maven" }),
            )
            .await;
        assert!(
            r.status.is_success(),
            "create {key}: {} {}",
            r.status,
            r.body
        );
        fx.repos.push(key.clone());
    }
    let here_id: Uuid = arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
        .bind(&here)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    let jar = "org/fj/lib/1.0/lib-1.0.jar";
    let r = fx
        .put_file(&there, jar, &admin, b"PK-not-really-a-jar")
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "deploy jar: {}", r.body);

    let latest = format!("/artifactory/api/search/latestVersion?g=org.fj&a=lib&repos={there}");
    let r = fx.get(&latest, &admin).await;
    assert_eq!(r.status, StatusCode::OK, "unrestricted admin: {}", r.body);

    // An admin token restricted to another repository is no admin of `there`.
    let restricted = fx.token(&fx.admin.clone(), None, Some(vec![here_id]));
    let r = fx.get(&latest, &restricted).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_FOUND,
        "restricted admin, latestVersion: {}",
        r.body
    );
    let pom = format!("/artifactory/api/maven/generatePom/{there}/{jar}");
    let r = fx.send("POST", &pom, &restricted, &[], Vec::new()).await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "restricted admin, generatePom: {}",
        r.body
    );
    assert!(
        !fx.exists(&there, "org/fj/lib/1.0/lib-1.0.pom").await,
        "the refused generatePom wrote a POM"
    );

    fx.teardown().await;
}

// ===========================================================================
// Bearer-only services refuse API keys (review A1)
// ===========================================================================

/// A request with exactly `headers` (no bearer added), through the full
/// router.
async fn send_raw(
    fx: &Fixture,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> Reply {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = create_router(fx.state.clone())
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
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

/// The Event service, OneModel GraphQL and Access log shipping take access
/// tokens only. A valid admin API key resolves to the admin, but sent as
/// `X-API-Key`, `Authorization: ApiKey` or `X-JFrog-Art-Api` it must be
/// refused `401` before the handler runs: nothing is created.
#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn bearer_only_services_refuse_an_admin_api_key() {
    let fx = fixture!();
    let auth = AuthService::new(
        fx.pool.clone(),
        std::sync::Arc::new(fx.state.config.clone()),
    );
    let (api_key, _) = auth
        .generate_api_token(fx.admin.id, &fx.name("ak"), vec!["*".into()], None)
        .await
        .expect("mint api key");
    let sub_key = fx.name("a1sub").replace('-', "_");
    let subscription = json!({
        "key": sub_key,
        "enabled": false,
        "event_filter": {"domain": "artifact", "event_types": ["deployed"], "criteria": {}},
        "handlers": [{"handler_type": "webhook", "url": "https://example.com/hook"}],
    });
    let graphql = json!({ "query": "{ __typename }" });
    let authz = format!("ApiKey {api_key}");
    let carriers: [(&str, &str); 3] = [
        ("x-api-key", &api_key),
        ("authorization", &authz),
        ("x-jfrog-art-api", &api_key),
    ];
    // The key itself is valid: a native API accepts it.
    let r = send_raw(
        &fx,
        "GET",
        "/api/v1/repositories",
        &[carriers[0]],
        json!(null),
    )
    .await;
    assert_ne!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "api key resolves: {}",
        r.body
    );

    for carrier in carriers {
        for (method, uri, body) in [
            ("POST", "/event/api/v1/subscriptions", &subscription),
            ("GET", "/event/api/v1/subscriptions", &json!(null)),
            ("POST", "/onemodel/api/v1/graphql", &graphql),
            ("GET", "/access/api/v1/logshipping/config", &json!(null)),
        ] {
            let r = send_raw(&fx, method, uri, &[carrier], body.clone()).await;
            assert_eq!(
                r.status,
                StatusCode::UNAUTHORIZED,
                "{method} {uri} with {}: {}",
                carrier.0,
                r.body
            );
        }
    }
    let stored: Option<i32> =
        arsenal_store::query_scalar("SELECT 1 FROM compat_event_subscriptions WHERE key = $1")
            .bind(&sub_key)
            .fetch_optional(&fx.pool)
            .await
            .unwrap();
    assert!(stored.is_none(), "an API key created a subscription");

    // The same admin with an access token passes the bearer-only check.
    let r = fx
        .get("/event/api/v1/subscriptions", &fx.admin_bearer)
        .await;
    assert_eq!(r.status, StatusCode::OK, "bearer list: {}", r.body);
    let r = fx
        .json(
            "POST",
            "/onemodel/api/v1/graphql",
            &fx.admin_bearer,
            graphql,
        )
        .await;
    assert_ne!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "bearer graphql: {}",
        r.body
    );

    fx.teardown().await;
}

/// Instance operations can span repositories. Even an administrator cannot
/// use a repository-restricted token for these reads or for preheat jobs.
#[tokio::test]
#[ignore = "requires an isolated IndentiaDB tenant"]
async fn instance_operations_require_an_unrestricted_admin() {
    let mut fx = fixture!();
    let (_, user) = fx.user("instance").await;
    let restricted = fx.token(&fx.admin, None, Some(vec![Uuid::new_v4()]));
    for uri in [
        "/api/v1/governance/applications",
        "/api/v1/distribution/edges",
        "/api/v1/runtime/overview",
        "/api/v1/supply-chain/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/applications",
        "/api/v1/dragonfly/preheat/1",
    ] {
        for bearer in [&user, &restricted] {
            let r = fx.get(uri, bearer).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{uri}: {}", r.body);
        }
        // Never contact external services from this access-control test.
        if !uri.contains("/dragonfly/") && !uri.contains("/supply-chain/") {
            let r = fx.get(uri, &fx.admin_bearer).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.body);
        }
    }
    let uri = "/api/v1/dragonfly/preheat";
    for bearer in [&user, &restricted] {
        let r = fx
            .json(
                "POST",
                uri,
                bearer,
                json!({"image":"local/team/app","reference":"v1"}),
            )
            .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{uri}: {}", r.body);
    }
    let r = fx
        .json(
            "POST",
            uri,
            &fx.admin_bearer,
            json!({"image":"local/team/app","reference":"v1","url":"https://other.example.org"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    fx.teardown().await;
}
