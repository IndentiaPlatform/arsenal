//! The content dispatcher (N3.0): `/repository/<name>/<path>` onto the
//! native format routes.
//!
//! Order of the checks, as Nexus applies them:
//!
//! 1. the repository by its exact name (a repository being deleted is
//!    already gone) → `404 Repository not found`;
//! 2. `online:false` → `503 Repository offline`, reads and writes alike;
//! 3. the repository-view privilege of the method (`read` for GET/HEAD,
//!    `edit`/`add` for PUT, `delete` for DELETE);
//! 4. groups and proxies are read-only → `405` with `Allow: GET,HEAD`;
//! 5. a proxy's routing rule → `403` before any remote fetch;
//! 6. a hosted raw/maven2 `PUT`: the write policy, then strict content
//!    type validation ([`policy`]);
//! 7. the native route of the format, then the Nexus answer for it
//!    (`201`/`204` without a body for raw writes, Nexus error bodies).

use axum::{
    body::Body,
    extract::{Path, Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Extension, Router,
};
use tower::ServiceExt;

use crate::api::SharedState;
use crate::compat::nexus::auth::{unauthorized, NexusPrincipal};
use crate::compat::nexus::authz::{deny, Authz};
use crate::compat::nexus::error::NexusError;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::{handlers, routing};
use crate::compat::nexus::security::{realm_tokens, selectors};
use crate::compat::nexus::system::webhooks;
use crate::compat::nexus::CONTENT_PREFIX;

use super::{headers, policy};

/// The internal, fully stated native router the dispatcher forwards to.
#[derive(Clone)]
pub struct NativeRouter(pub Router);

/// The text Nexus answers for a name it does not know.
pub const NOT_FOUND: &str = "Repository not found";
/// The text of an offline repository.
pub const OFFLINE: &str = "Repository offline";
/// The text of `/repository/<name>` with nothing after the name.
pub const NO_PATH: &str = "Repository path must have another '/' after initial '/'";
/// The text of a directory path on a raw repository (U+2019 apostrophe).
pub const NO_BROWSE: &str = "You can\u{2019}t browse this way";
/// The methods a hosted raw/maven2 repository answers.
pub const HOSTED_ALLOW: &str = "GET,HEAD,PUT,DELETE";

/// `/repository` and `/repository/*rest`, forwarding to `native`.
pub fn routes(native: Router) -> Router<SharedState> {
    Router::new()
        .route(CONTENT_PREFIX, any(not_found))
        .route(&format!("{CONTENT_PREFIX}/{{*rest}}"), any(dispatch))
        .layer(Extension(NativeRouter(native)))
}

/// `404 Repository not found` in plain text.
pub async fn not_found() -> Response {
    NexusError::plain(StatusCode::NOT_FOUND, NOT_FOUND).into_response()
}

/// `<repo>/<path>` → `(repo, "/<path>")`.
pub fn split(rest: &str) -> (&str, String) {
    let rest = rest.trim_start_matches('/');
    match rest.split_once('/') {
        Some((repo, path)) => (repo, format!("/{path}")),
        None => (rest, "/".to_string()),
    }
}

/// The repository-view action Nexus checks for `method` on `format`.
pub fn view_action(method: &Method, format: &str) -> &'static str {
    match *method {
        Method::GET | Method::HEAD | Method::OPTIONS => "read",
        Method::DELETE => "delete",
        _ if format == "raw" => "edit",
        _ => "add",
    }
}

/// The fork's own `permissions` action for a Nexus view action.
///
/// Nexus splits a write into `add` (create) and `edit` (overwrite); the native
/// model has a single `write`. `browse` maps to `read` for the same reason
/// [`view_action`] treats a GET as a read: it is the native read ceiling, and
/// the native gate is the stricter of the two.
fn native_action(view_action: &str) -> &'static str {
    match view_action {
        "add" | "edit" => "write",
        "delete" => "delete",
        _ => "read",
    }
}

/// Whether the fork's own permission model admits this principal on `repo_id`.
///
/// # Why the compat layer asks the native question at all
///
/// The Nexus privilege engine and the fork's `permissions` table must agree in
/// **both** directions. [`crate::compat::nexus::projection`] covers one: it
/// recomputes native `permissions` rows from every principal's effective Nexus
/// privileges. The other direction had no answer, and the asymmetry is
/// observable: a principal granted the action natively — a group `permissions`
/// row, or a role assignment — but holding no generated
/// `nx-repository-view-<fmt>-<repo>-<action>` privilege is *admitted* on
/// `/api/v1/...` and `/v2/...` and *refused* on `/repository/...`, which is the
/// same repository through a different door.
///
/// A CI OIDC service account is exactly that shape: its identity mapping
/// confers native grants (`allowed_repo_ids` is only a ceiling; the grant comes
/// from the bound group), and nothing in it produces a Nexus role. Its pushes
/// therefore failed with an empty 403 on the connector while the REST path
/// accepted the same write.
///
/// Fail-closed: any lookup error answers `false`, and `anonymous` is not
/// consulted (its native grants are already projected into Nexus privileges).
async fn native_permits(
    state: &SharedState,
    principal: &NexusPrincipal,
    repo_id: uuid::Uuid,
    view_action: &str,
) -> bool {
    let NexusPrincipal::User(ext) = principal else {
        return false;
    };
    crate::services::permission_service::PermissionService::new(state.db.clone())
        .check_repository_action(
            ext.user_id,
            repo_id,
            native_action(view_action),
            ext.is_admin,
        )
        .await
        .unwrap_or(false)
}

/// `405` with `Allow` and the method name as the text body, as Nexus
/// answers a write to a read-only repository.
pub fn method_not_allowed(method: &Method, allow: &'static str) -> Response {
    let mut resp = (StatusCode::METHOD_NOT_ALLOWED, method.as_str().to_string()).into_response();
    let h = resp.headers_mut();
    h.insert(header::ALLOW, HeaderValue::from_static(allow));
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain;charset=utf-8"),
    );
    resp
}

/// Whether `rest` (below `/repository/`) names a repository with no `/`
/// after it.
pub fn lacks_path(rest: &str) -> bool {
    !rest.trim_start_matches('/').contains('/')
}

/// Whether a hosted repository of `format` refuses `method` outright: the
/// raw and maven2 handlers know only GET, HEAD, PUT and DELETE.
pub fn hosted_refuses(format: &str, method: &Method) -> bool {
    matches!(format, "raw" | "maven2")
        && !matches!(
            *method,
            Method::GET | Method::HEAD | Method::PUT | Method::DELETE
        )
}

/// Whether a read of `path` on a repository of `format` asks for a
/// directory, which Nexus does not list on the content URL.
pub fn is_directory_read(format: &str, method: &Method, path: &str) -> bool {
    format == "raw" && matches!(*method, Method::GET | Method::HEAD) && path.ends_with('/')
}

/// Whether a repository of `kind` refuses `method` as read-only.
pub fn read_only_refuses(kind: NexusType, method: &Method) -> bool {
    kind != NexusType::Hosted && !matches!(*method, Method::GET | Method::HEAD)
}

/// The native URL of `path` (leading `/`) in the repository `repo` of the
/// Nexus `format`, for `method`. `None` when the format has no native mount.
pub fn native_target(format: &str, method: &Method, repo: &str, path: &str) -> Option<String> {
    let repo = urlencoding::encode(repo);
    if format == "raw" {
        let prefix = match *method {
            Method::GET | Method::HEAD => "/general",
            _ => crate::compat::content::rewrite::GENERIC_WRITE_PREFIX,
        };
        return Some(format!("{prefix}/{repo}{path}"));
    }
    if matches!(format, "docker" | "oci") {
        let rest = path.strip_prefix("/v2")?;
        return Some(match rest {
            "" | "/" => "/v2/".to_string(),
            _ => format!("/v2/{repo}{rest}"),
        });
    }
    let prefix = match format {
        "maven2" => "/maven",
        "npm" => "/npm",
        "pypi" => "/pypi",
        "nuget" => "/nuget",
        "apt" => "/debian",
        "cargo" => "/cargo",
        "helm" => "/helm",
        "rubygems" => "/gems",
        "go" => "/go",
        "conan" => "/conan",
        "conda" => "/conda",
        "cocoapods" => "/cocoapods",
        "r" => "/cran",
        "yum" => "/rpm",
        "gitlfs" => "/lfs",
        "huggingface" => "/huggingface",
        "composer" => "/composer",
        _ => return None,
    };
    Some(format!("{prefix}/{repo}{path}"))
}

pub(super) async fn dispatch(
    State(state): State<SharedState>,
    Extension(NativeRouter(native)): Extension<NativeRouter>,
    Path(rest): Path<String>,
    request: Request,
) -> Response {
    let full = request.uri().path().to_string();
    if lacks_path(&rest) {
        return NexusError::plain(StatusCode::BAD_REQUEST, NO_PATH).into_response();
    }
    let (name, _) = split(&rest);
    // The path as sent (still percent-encoded), below the repository.
    let raw_path = raw_repository_path(&full);
    let path = decoded(&raw_path);

    let deferred = request
        .extensions()
        .get::<realm_tokens::Deferred>()
        .copied();
    let repo = match handlers::find(&state, name).await {
        Ok(Some(r)) => r,
        Ok(None) if deferred.is_some() => return unauthorized(&full),
        Ok(None) => return not_found().await,
        Err(e) => return e.into_response(),
    };
    let method = request.method().clone();
    let docker = super::docker::is_docker(&repo.format);
    // No valid credential (SECURITY-053, 054): the npm login and the docker
    // token answer it themselves, docker repositories challenge their way.
    if let Some(d) = deferred {
        if repo.format == "npm" && realm_tokens::is_npm_login(&method, &path) {
            return realm_tokens::npm_login(&state, request).await;
        }
        if repo.format == "npm" && !d.invalid {
            if let Some(answer) = super::npm_hosted::anonymous(&method, &path) {
                return answer;
            }
        }
        if repo.format == "nuget" && !d.invalid {
            let base = crate::api::extractors::request_base_url_from_request(
                request.headers(),
                Some(request.uri()),
            );
            if let Some(answer) =
                super::nuget_hosted::anonymous(&state, &repo, &method, &path, &base).await
            {
                return answer;
            }
        }
        if !d.invalid {
            if let Some(answer) =
                super::cocoapods_proxy::anonymous(&state, &repo, &method, &path).await
            {
                return answer;
            }
        }
        if docker && !d.invalid && realm_tokens::is_docker_token(&method, &path) {
            return realm_tokens::docker_token(&state, &NexusPrincipal::Unauthenticated).await;
        }
        if docker {
            let base = crate::api::extractors::request_base_url_from_request(
                request.headers(),
                Some(request.uri()),
            );
            let root = crate::compat::nexus::docker::path_form::token_root(&base, &request);
            let force_basic = repo.docker_force_basic_auth();
            return realm_tokens::docker_challenge(&state.db, &root, force_basic, &method, &path)
                .await;
        }
        return unauthorized(&full);
    }
    if !repo.online() {
        return NexusError::plain(StatusCode::SERVICE_UNAVAILABLE, OFFLINE).into_response();
    }
    // A realm key works on its own format's repositories only.
    if let Some(realm_tokens::ViaRealm(realm)) = request.extensions().get() {
        if realm_tokens::format_of(realm) != Some(repo.format.as_str()) {
            return unauthorized(&full);
        }
    }
    let client_ip = crate::api::middleware::client_ip::current_client_ip()
        .or_else(|| {
            request
                .extensions()
                .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
                .map(|ci| ci.0.ip())
        })
        .map(|ip| ip.to_string());
    let principal = request
        .extensions()
        .get::<NexusPrincipal>()
        .cloned()
        .unwrap_or(NexusPrincipal::Unauthenticated);
    let authz = request
        .extensions()
        .get::<Authz>()
        .cloned()
        .unwrap_or_else(|| Authz::native(state.db.clone()));
    if docker && realm_tokens::is_docker_token(&method, &path) {
        return realm_tokens::docker_token(&state, &principal).await;
    }
    // The registry ping of an anonymous caller is challenged like an
    // unauthenticated one, as Nexus does: a docker client then fetches the
    // anonymous token and pulls with it. Without the challenge the client
    // never asks for a token and the native ping's own challenge answers.
    if docker
        && matches!(principal, NexusPrincipal::Anonymous { .. })
        && matches!(method, Method::GET | Method::HEAD)
        && matches!(path.as_str(), "/v2" | "/v2/")
    {
        let base = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let root = crate::compat::nexus::docker::path_form::token_root(&base, &request);
        let force_basic = repo.docker_force_basic_auth();
        return realm_tokens::docker_challenge(&state.db, &root, force_basic, &method, &path).await;
    }
    if repo.format == "npm" && realm_tokens::is_npm_login(&method, &path) {
        return realm_tokens::npm_login(&state, request).await;
    }
    // `npm audit` POSTs, but it reads: Nexus answers its Pro-only banner
    // (400) to anyone who may read the repository, anonymous included.
    let action = if repo.format == "npm"
        && method == Method::POST
        && super::npm_doc::parse(&path) == super::npm_doc::Op::Audit
    {
        "read"
    } else {
        view_action(&method, &repo.format)
    };
    let permission = format!(
        "nexus:repository-view:{}:{}:{action}",
        repo.format, repo.repo.key,
    );
    let perms = authz.permissions_of(&principal).await;
    // Allowed by a content-selector privilege only (REQ-NEXUS-SECURITY-024).
    let via_selector = !perms.permits_str(&permission);
    if via_selector
        && !selectors::permits_path(
            &state.db,
            &perms,
            &repo.format,
            &repo.repo.key,
            action,
            &path,
        )
        .await
        // The two authorization models must agree both ways; see
        // [`native_permits`]. Without this, a principal the native API
        // authorizes is refused on the Nexus-compatible content path.
        && !native_permits(&state, &principal, repo.repo.id, action).await
    {
        return deny(&principal, &full);
    }
    // The lifecycle guard holds on Nexus content writes too (merge review
    // finding 5): a file promoted into a release bundle is not overwritten
    // or deleted, and a bundle repository takes no direct writes.
    if let Some(e) =
        crate::compat::lifecycle::guard::refusal(&state.db, &repo.repo.key, &path, &method).await
    {
        return NexusError::plain(e.status, e.messages.join("; ")).into_response();
    }
    if let Some(answer) = match repo.format.as_str() {
        "npm" => realm_tokens::npm_route(&state, &principal, &method, &path, &full).await,
        "conan" => realm_tokens::conan_route(&state, &principal, &method, &path, &full).await,
        _ => None,
    } {
        return answer;
    }
    if repo.format == "npm" {
        if let Some(answer) = super::npm_hosted::early(repo.kind, &method, &path) {
            return answer;
        }
    }
    if docker && super::docker::group_write(repo.kind, &method) {
        return super::docker::group_denied();
    }
    let registry = super::docker_v2::registry_root(
        &crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        ),
        &repo.repo.key,
    );
    if docker && super::docker::is_catalog(&method, &path) {
        let oci = repo.format == "oci";
        let query = request.uri().query();
        return super::docker::catalog(&state.db, repo.repo.id, &method, oci, &registry, query)
            .await;
    }
    if docker && super::docker_v1::is_v1(&path) && repo.docker_v1_enabled() {
        let base = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        return super::docker_v1::handle(&state, &repo, &base, &path, request).await;
    }
    let docker_op = docker.then(|| super::docker_v2::parse(&path));
    if docker && repo.kind == NexusType::Proxy && !matches!(method, Method::GET | Method::HEAD) {
        // A docker proxy opens no upload session.
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    }
    let request = match (&docker_op, repo.kind, &method) {
        (Some(super::docker_v2::Op::Blob { digest, .. }), NexusType::Hosted, &Method::DELETE) => {
            return super::docker_v2::delete_blob(&state.db, repo.repo.id, digest).await;
        }
        (Some(super::docker_v2::Op::Manifest { .. }), NexusType::Hosted, &Method::PUT) => {
            match super::docker_v2::check_manifest_blobs(&state.db, repo.repo.id, request).await {
                Ok(r) => r,
                Err(refusal) => return refusal,
            }
        }
        _ => request,
    };
    // A blob HEAD whose sha1 (ETag) is not known yet is read once.
    let blob_digest = match &docker_op {
        Some(super::docker_v2::Op::Blob { digest, .. })
            if matches!(method, Method::GET | Method::HEAD) =>
        {
            Some(digest.clone())
        }
        _ => None,
    };
    let head_as_get = match &blob_digest {
        Some(d) if method == Method::HEAD => super::docker_v2::head_as_get(&state.db, d).await,
        _ => false,
    };
    if read_only_refuses(repo.kind, &method) {
        let no_upload_route = repo.format == "helm"
            || (repo.format == "npm" && repo.kind == NexusType::Proxy)
            || (repo.format == "nuget" && repo.kind == NexusType::Group)
            || repo.format == "conan"
            || repo.format == "composer"
            || repo.format == "pub"
            || repo.format == "swift";
        if no_upload_route {
            // npm proxies and helm proxies and groups have no upload route at all.
            return NexusError::html(StatusCode::NOT_FOUND).into_response();
        }
        return method_not_allowed(&method, "GET,HEAD");
    }
    if repo.kind == NexusType::Hosted && hosted_refuses(&repo.format, &method) {
        return method_not_allowed(&method, HOSTED_ALLOW);
    }
    if is_directory_read(&repo.format, &method, &path) {
        let resp = NexusError::plain(StatusCode::NOT_FOUND, NO_BROWSE).into_response();
        return if method == Method::HEAD {
            let (parts, _) = resp.into_parts();
            Response::from_parts(parts, Body::empty())
        } else {
            resp
        };
    }
    let mut request = request;
    if via_selector && super::selected::applies(repo.kind, &method) {
        if let Some(resp) =
            super::selected::serve(&state, &repo, &method, &path, &mut request).await
        {
            return resp;
        }
    }
    if repo.kind == NexusType::Proxy {
        if let Some(blocked) = routing::gate(&state.db, &repo.repo.key, &path).await {
            return blocked;
        }
    }
    let request = if repo.kind == NexusType::Hosted
        && method == Method::PUT
        && policy::applies_to(&repo.format)
    {
        match hosted_upload_rules(&state, &repo, &path, request).await {
            Ok(r) => r,
            Err(refusal) => return refusal,
        }
    } else {
        request
    };
    if repo.format == "npm" && super::npm::moves_latest(&method, &path) {
        return super::npm::latest_refused();
    }
    let request = if repo.format == "npm" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::npm_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            base_url: &base_url,
            raw_path: &raw_path,
        };
        match super::npm_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = match repo.format.as_str() {
        "maven2" => {
            match super::maven::intercept(&state.db, &native, &repo, &method, &path, request).await
            {
                Ok(answer) => return answer,
                Err(request) => *request,
            }
        }
        _ => request,
    };
    let request = if repo.format == "pypi" {
        let ctx = super::pypi_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
        };
        match super::pypi_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = if repo.format == "helm" {
        let ctx = super::helm_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            principal: &principal,
        };
        match super::helm_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = if repo.format == "go" {
        let ctx = super::go_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            principal: &principal,
        };
        match super::go_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = if repo.format == "nuget" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::nuget_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            principal: &principal,
            base_url: &base_url,
        };
        match super::nuget_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = if repo.format == "rubygems" {
        let ctx = super::rubygems_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            principal: &principal,
        };
        match super::rubygems_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = if repo.format == "apt" {
        let ctx = super::apt_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            principal: &principal,
        };
        match super::apt_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = if repo.format == "yum" {
        let ctx = super::yum_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            principal: &principal,
        };
        match super::yum_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = if repo.format == "cargo" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::cargo_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            base_url: &base_url,
        };
        match super::cargo_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    let request = if repo.format == "conan" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::conan_hosted::Ctx {
            state: &state,
            native: &native,
            repo: &repo,
            principal: &principal,
            base_url: &base_url,
        };
        match super::conan_hosted::intercept(&ctx, &method, &path, request).await {
            Ok(answer) => return answer,
            Err(request) => *request,
        }
    } else {
        request
    };
    if repo.format == "composer" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::composer_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
            base_url: &base_url,
        };
        return super::composer_hosted::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "pub" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::pub_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
            base_url: &base_url,
        };
        return super::pub_hosted::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "gitlfs" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::gitlfs_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
            base_url: &base_url,
        };
        return super::gitlfs_hosted::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "swift" {
        let ctx = super::swift_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
        };
        return super::swift_hosted::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "ansiblegalaxy" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::ansible_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
            base_url: &base_url,
        };
        return super::ansible_hosted::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "conda" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::conda_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
            base_url: &base_url,
        };
        return super::conda_hosted::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "cocoapods" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::cocoapods_proxy::Ctx {
            state: &state,
            repo: &repo,
            base_url: &base_url,
        };
        return super::cocoapods_proxy::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "huggingface" {
        let ctx = super::huggingface_proxy::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
        };
        return super::huggingface_proxy::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "p2" {
        let ctx = super::p2_proxy::Ctx {
            state: &state,
            repo: &repo,
        };
        return super::p2_proxy::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "alpine" {
        let ctx = super::alpine_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
        };
        return super::alpine_hosted::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "r" {
        let ctx = super::r_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
        };
        return super::r_hosted::intercept(&ctx, &method, &path, request).await;
    }
    if repo.format == "terraform" {
        let base_url = crate::api::extractors::request_base_url_from_request(
            request.headers(),
            Some(request.uri()),
        );
        let ctx = super::terraform_hosted::Ctx {
            state: &state,
            repo: &repo,
            principal: &principal,
            base_url: &base_url,
        };
        return super::terraform_hosted::intercept(&ctx, &method, &path, request).await;
    }
    let pypi_read = (repo.format == "pypi" && matches!(method, Method::GET | Method::HEAD))
        .then(|| super::pypi::read_of(&path))
        .flatten();
    if let (NexusType::Group, Some(read)) = (repo.kind, &pypi_read) {
        return super::pypi::group_read(&native, &repo, &method, read, request).await;
    }
    let raw_path = if repo.format == "pypi" {
        super::pypi::native_path(&raw_path)
    } else {
        raw_path
    };
    let nuget = (repo.format == "nuget").then(|| super::nuget::route(&method, &raw_path));
    let base_url = crate::api::extractors::request_base_url_from_request(
        request.headers(),
        Some(request.uri()),
    );
    let raw_path = match &nuget {
        Some(super::nuget::Route::Index) => {
            return super::nuget::index(&state, &repo, &base_url, &method).await;
        }
        Some(super::nuget::Route::Push) => "/api/v2/package/".to_string(),
        Some(super::nuget::Route::Native(p) | super::nuget::Route::Document(p)) => p.clone(),
        None => raw_path,
    };
    let raw_path = if repo.format == "cargo" {
        super::cargo::native_path(&method, &raw_path)
    } else {
        raw_path
    };
    let raw_path = if repo.format == "conan" {
        super::conan_hosted::native_path(&raw_path)
    } else {
        raw_path
    };
    let raw_path = if repo.format == "helm" {
        super::helm::native_path(&method, &raw_path)
    } else {
        raw_path
    };
    let maven_target = (repo.format == "maven2")
        .then(|| super::maven::native_target(repo.kind, &method, &repo.repo.key, &raw_path))
        .flatten();
    let Some(target) =
        maven_target.or_else(|| native_target(&repo.format, &method, &repo.repo.key, &raw_path))
    else {
        return NexusError::html(StatusCode::NOT_FOUND).into_response();
    };
    let (mut request, read) = match read_headers(&state, &repo, &method, &path, request).await {
        Ok(r) => r,
        Err(answered) => return answered,
    };
    // A PyPI `/simple/` page is rewritten on the way back as well.
    let pypi_page = pypi_read.filter(|r| !matches!(r, super::pypi::Read::Package { .. }));
    if pypi_page.is_some() {
        super::pypi::prepare_page_request(&mut request);
    }
    // An npm packument is rewritten on the way back, so it must come uncompressed.
    let npm_base =
        (repo.format == "npm" && super::npm::is_packument_read(&method, &path)).then(|| {
            request.headers_mut().remove(header::ACCEPT_ENCODING);
            base_url.clone()
        });
    // So must a NuGet registration or search document.
    let nuget_document = matches!(nuget, Some(super::nuget::Route::Document(_)));
    // And a helm index.
    if nuget_document || (repo.format == "helm" && super::helm::is_index(&path)) {
        request.headers_mut().remove(header::ACCEPT_ENCODING);
    }
    if repo.format == "npm" && super::npm::is_publish(&method, &path) {
        let allow = repo.write_policy() == "ALLOW";
        let (parts, body) = match super::npm::hold_body(request).await {
            Ok(held) => held,
            Err(refused) => return refused,
        };
        return npm_publish(&native, &parts, body, &target, &repo.repo.key, allow).await;
    }
    // Whether an upload overwrites (asset UPDATED) or creates (REQ-NEXUS-SYSTEM-045).
    let existed = method == Method::PUT
        && webhooks::live_asset(&state.db, repo.repo.id, &path)
            .await
            .is_some();
    if head_as_get {
        *request.method_mut() = Method::GET;
    }
    // An anonymous docker read reaches the native registry with its
    // anonymous pull token: the native `/v2` handlers serve a caller without
    // credentials only that way, and then only where an anonymous read rule
    // (the projection of the Nexus anonymous user's privileges) grants it.
    if docker && matches!(principal, NexusPrincipal::Anonymous { .. }) {
        request.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer anonymous"),
        );
    }
    let forwarded = match crate::compat::content::rebuild(request, &target) {
        Ok(r) => r,
        Err(_) => return NexusError::html(StatusCode::BAD_REQUEST).into_response(),
    };
    let response = match native.oneshot(forwarded).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    // A helm proxy chart its cached upstream index does not list.
    let response = if repo.format == "helm" {
        let status = response.status();
        super::helm::proxy_chart_fallback(&state, &repo, &method, &path, status)
            .await
            .unwrap_or(response)
    } else {
        response
    };
    if docker && repo.kind == NexusType::Proxy {
        if let Some(answer) = super::docker_v2::upstream_unavailable(&method, &response) {
            return answer;
        }
    }
    if repo.kind == NexusType::Proxy && super::proxy::is_upstream_failure(response.status()) {
        return upstream_failure(&repo.format, &method);
    }
    let disposition = repo.content_disposition();
    let response = match &read {
        Some(stored) => headers::apply(response, stored, disposition.as_deref()),
        // A proxy's first fetch: nothing was stored before it.
        None if repo.kind == NexusType::Proxy && matches!(method, Method::GET | Method::HEAD) => {
            headers::apply_disposition(response, disposition.as_deref())
        }
        None => response,
    };
    let response = translate(&repo.format, &method, &full, response);
    let response = match repo.format.as_str() {
        "apt" => super::apt::finish_read(&state, &repo, &method, &path, response).await,
        "helm" => super::helm::finish_read(&state, &repo, &method, &path, response).await,
        "maven2" => super::maven::finish(&state.db, &repo, &method, &path, response).await,
        "pypi" => super::pypi::finish_read(&method, &path, response),
        "yum" => super::yum_hosted::finish_read(&repo, &method, &path, response),
        "cargo" => super::cargo_hosted::finish_read(&method, &path, response).await,
        "conan" => super::conan_hosted::finish_write(
            &method,
            super::conan_hosted::finish_read(&method, &path, response).await,
        ),
        "npm" if super::npm_hosted::is_tarball_read(&method, &path) => {
            super::npm_hosted::tarball_type(response)
        }
        _ => response,
    };
    let response = if docker {
        let response = match &blob_digest {
            Some(d) => {
                super::docker_v2::with_etag(&state.db, d, method == Method::HEAD, response).await
            }
            None => response,
        };
        super::docker::rewrite(&repo.repo.key, &registry, &method, &path, response).await
    } else {
        response
    };
    let response = match &npm_base {
        Some(base) => super::npm::rewrite_packument(response, base, &repo.repo.key).await,
        None => response,
    };
    let response = match &pypi_page {
        Some(read) => super::pypi::rewrite_response(&state, &repo, read, &method, response).await,
        None => response,
    };
    let response = match &nuget {
        Some(super::nuget::Route::Document(_)) => {
            super::nuget::rewrite_response(response, &base_url, &repo.repo.key).await
        }
        Some(super::nuget::Route::Push) => super::nuget::pushed(response),
        _ => response,
    };
    if method == Method::PUT && response.status().is_success() {
        super::assets::record_upload(&state.db, repo.repo.id, &path, client_ip).await;
        if let Some((id, storage_key)) = webhooks::live_asset(&state.db, repo.repo.id, &path).await
        {
            webhooks::uploaded(
                super::assets::asset_ref(&repo, id, &path, storage_key),
                !existed,
            );
        }
    }
    response
}

/// An npm publish onto the native `target`: `200 {"success":true}` when it
/// went through; under `allow` (writePolicy `ALLOW`) a version the native
/// handler refuses as existing is unpublished and the document sent again.
pub(super) async fn npm_publish(
    native: &axum::Router,
    parts: &axum::http::request::Parts,
    body: axum::body::Bytes,
    target: &str,
    repo: &str,
    allow: bool,
) -> Response {
    use super::npm;
    let forward = |method: Method, uri: &str, body: axum::body::Bytes| {
        let req = npm::request_like(parts, method, uri, body);
        let native = native.clone();
        async move {
            let req = match req {
                Ok(r) => r,
                Err(_) => return NexusError::html(StatusCode::BAD_REQUEST).into_response(),
            };
            match native.oneshot(req).await {
                Ok(r) => r,
                Err(never) => match never {},
            }
        }
    };
    let mount = format!("/npm/{}", urlencoding::encode(repo));
    let mut response = forward(Method::PUT, target, body.clone()).await;
    if allow && response.status() == StatusCode::CONFLICT {
        let doc: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        for tarball in npm::replaced_tarballs(&doc) {
            let uri = format!("{mount}{tarball}");
            forward(Method::DELETE, &uri, axum::body::Bytes::new()).await;
        }
        response = forward(Method::PUT, target, body.clone()).await;
    }
    if !response.status().is_success() {
        return translate("npm", &Method::PUT, parts.uri.path(), response);
    }
    // Nexus keeps `latest` where the publish put it; the native handler
    // derives it by semver unless it was set through the dist-tags route.
    if let Some((name, version)) = npm::published_latest(&body) {
        let (uri, tag) = npm::latest_tag_put(&mount, &name, &version);
        forward(Method::PUT, &uri, tag).await;
    }
    npm::published()
}

/// The stored asset behind a `GET`/`HEAD` of `path`, for the Nexus read
/// headers: a request the client already holds is answered `304` here, any
/// other one goes on without its preconditions. Paths with no asset of
/// their own (group members, generated indexes) keep the native answer.
async fn read_headers(
    state: &SharedState,
    repo: &handlers::Resolved,
    method: &Method,
    path: &str,
    mut request: Request,
) -> Result<(Request, Option<headers::Stored>), Response> {
    if !matches!(*method, Method::GET | Method::HEAD) || repo.kind == NexusType::Group {
        return Ok((request, None));
    }
    let native_path = (repo.format == "npm")
        .then(|| super::npm_doc::native_asset_path(path))
        .flatten();
    let pypi_path = (repo.format == "pypi")
        .then(|| super::pypi::stored_path(path))
        .flatten();
    let path = native_path
        .as_deref()
        .or(pypi_path.as_deref())
        .unwrap_or(path);
    let stored = headers::stored(&state.db, repo.repo.id, path)
        .await
        .map_err(db_error)?;
    let Some(stored) = stored else {
        return Ok((request, None));
    };
    if headers::Conditions::take(&mut request).fresh(&stored) {
        return Err(headers::not_modified(&stored));
    }
    Ok((request, Some(stored)))
}

/// The write policy, then strict content-type validation, of a hosted
/// `PUT` of `path` (decoded, leading `/`). Gives the request back (its body
/// whole) when the upload may go on.
async fn hosted_upload_rules(
    state: &SharedState,
    repo: &handlers::Resolved,
    path: &str,
    request: Request,
) -> Result<Request, Response> {
    let bare = path.trim_start_matches('/');
    if repo.format == "maven2" {
        let (version, layout) = repo.maven_policies();
        if let Some(refusal) = policy::maven_refusal(&version, &layout, bare) {
            return Err(refusal);
        }
    }
    let current = policy::current(&state.db, repo.repo.id, bare)
        .await
        .map_err(db_error)?;
    if let Some(refusal) = policy::write_policy_refusal(
        &repo.write_policy(),
        &repo.format,
        &repo.repo.key,
        bare,
        current.is_some(),
    ) {
        return Err(refusal);
    }
    let mut request = request;
    if let Some(sha256) = current.as_deref() {
        // ALLOW (or redeployable maven metadata) replaces the stored asset.
        if repo.format == "raw" {
            policy::unversion_raw(&state.db, repo.repo.id, bare)
                .await
                .map_err(db_error)?;
        }
        policy::replace_current(&mut request, sha256);
    }
    if !repo.strict_content_type() || policy::expected(path).is_none() {
        return Ok(request);
    }
    let (head, request) = policy::peek(request).await?;
    match policy::content_type_refusal(path, &head) {
        Some(refusal) => Err(refusal),
        None => Ok(request),
    }
}

/// A proxy read the native proxy could not answer because its upstream
/// failed and nothing was cached: the format's status with the HTML page
/// (no body for `HEAD`), never a `404`.
pub fn upstream_failure(format: &str, method: &Method) -> Response {
    let resp = NexusError::html(super::proxy::upstream_failure_status(format)).into_response();
    if *method == Method::HEAD {
        let (parts, _) = resp.into_parts();
        Response::from_parts(parts, Body::empty())
    } else {
        resp
    }
}

/// A database failure as the Nexus `500`.
fn db_error(e: arsenal_store::Error) -> Response {
    NexusError::from(crate::error::AppError::Database(e.to_string())).into_response()
}

/// The decoded path below the repository of a `/repository/<name>/<path>`
/// URL (`/` when there is none).
fn repository_path(full: &str) -> String {
    decoded(&raw_repository_path(full))
}

/// The path as sent (still percent-encoded) below the repository.
fn raw_repository_path(full: &str) -> String {
    full.strip_prefix(CONTENT_PREFIX)
        .and_then(|p| p.trim_start_matches('/').split_once('/'))
        .map(|(_, p)| format!("/{p}"))
        .unwrap_or_else(|| "/".to_string())
}

/// `raw` percent-decoded (as sent when it does not decode).
fn decoded(raw: &str) -> String {
    urlencoding::decode(raw)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| raw.to_string())
}

/// The Nexus answer for a native content response.
pub fn translate(format: &str, method: &Method, path: &str, response: Response) -> Response {
    let status = response.status();
    if status.is_success() && format == "raw" {
        return match *method {
            Method::PUT => StatusCode::CREATED.into_response(),
            Method::DELETE => StatusCode::NO_CONTENT.into_response(),
            _ => response,
        };
    }
    match status {
        StatusCode::UNAUTHORIZED => unauthorized(path),
        StatusCode::FORBIDDEN => NexusError::empty(StatusCode::FORBIDDEN).into_response(),
        // A missing raw file: the path below the repository as the text
        // body (REQ-NEXUS-REPOS-136), as Nexus' content servlet answers.
        StatusCode::NOT_FOUND if matches!(format, "raw" | "maven2") && *method != Method::HEAD => {
            // maven2 names it without the leading `/` (REQ-NEXUS-FMT-A-040, 044).
            let below = repository_path(path);
            let text = match format {
                "maven2" => below.trim_start_matches('/').to_string(),
                _ => below,
            };
            NexusError::plain(StatusCode::NOT_FOUND, text).into_response()
        }
        StatusCode::NOT_FOUND if *method == Method::HEAD => {
            let resp = NexusError::html(StatusCode::NOT_FOUND).into_response();
            if *method == Method::HEAD {
                let (parts, _) = resp.into_parts();
                Response::from_parts(parts, Body::empty())
            } else {
                resp
            }
        }
        _ => response,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    /// The Nexus view action and the native `permissions` action are different
    /// vocabularies, and the compat layer consults both ([`native_permits`]),
    /// so the mapping is pinned here: a write through `/repository/...` must
    /// ask the native model for `write`, not for `add`.
    #[test]
    fn a_nexus_view_action_maps_onto_the_native_action_vocabulary() {
        assert_eq!(native_action("read"), "read");
        assert_eq!(native_action("browse"), "read");
        assert_eq!(native_action("add"), "write");
        assert_eq!(native_action("edit"), "write");
        assert_eq!(native_action("delete"), "delete");
        // Anything unmapped is a read: the stricter of the two, never a write.
        assert_eq!(native_action("*"), "read");
        assert_eq!(native_action(""), "read");
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn an_upstream_failure_is_the_html_page() {
        let resp = upstream_failure("raw", &Method::GET);
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap();
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("<title>503 - Arsenal</title>"));
        let head = upstream_failure("pub", &Method::HEAD);
        assert_eq!(head.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = axum::body::to_bytes(head.into_body(), 1 << 16)
            .await
            .unwrap();
        assert!(body.is_empty());
    }

    #[tokio::test]
    #[allow(clippy::disallowed_methods)]
    async fn a_missing_maven_file_is_named_without_its_slash() {
        let r = translate(
            "maven2",
            &Method::GET,
            "/repository/m/.index/x.properties",
            StatusCode::NOT_FOUND.into_response(),
        );
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b".index/x.properties");
    }

    #[test]
    fn content_paths_split_at_the_repository() {
        assert_eq!(
            split("raw-p/secret/x.txt"),
            ("raw-p", "/secret/x.txt".into())
        );
        assert_eq!(split("raw-p"), ("raw-p", "/".into()));
        assert_eq!(split("raw-p/"), ("raw-p", "/".into()));
    }

    #[test]
    fn actions_follow_the_method() {
        assert_eq!(view_action(&Method::GET, "raw"), "read");
        assert_eq!(view_action(&Method::HEAD, "maven2"), "read");
        assert_eq!(view_action(&Method::PUT, "raw"), "edit");
        assert_eq!(view_action(&Method::PUT, "maven2"), "add");
        assert_eq!(view_action(&Method::DELETE, "npm"), "delete");
    }

    #[test]
    fn groups_and_proxies_are_read_only() {
        for kind in [NexusType::Group, NexusType::Proxy] {
            assert!(read_only_refuses(kind, &Method::PUT));
            assert!(read_only_refuses(kind, &Method::DELETE));
            assert!(read_only_refuses(kind, &Method::POST));
            assert!(!read_only_refuses(kind, &Method::GET));
            assert!(!read_only_refuses(kind, &Method::HEAD));
        }
        assert!(!read_only_refuses(NexusType::Hosted, &Method::PUT));
    }

    #[test]
    fn a_repository_name_alone_lacks_a_path() {
        assert!(lacks_path("raw-h"));
        assert!(!lacks_path("raw-h/"));
        assert!(!lacks_path("raw-h/a.txt"));
        assert_eq!(
            NO_PATH,
            "Repository path must have another '/' after initial '/'"
        );
    }

    #[test]
    fn hosted_raw_and_maven_know_four_methods() {
        for fmt in ["raw", "maven2"] {
            for m in [Method::POST, Method::PATCH, Method::OPTIONS] {
                assert!(hosted_refuses(fmt, &m), "{fmt} {m}");
            }
            for m in [Method::GET, Method::HEAD, Method::PUT, Method::DELETE] {
                assert!(!hosted_refuses(fmt, &m), "{fmt} {m}");
            }
        }
        // npm/pypi/nuget publish through POST or their own verbs.
        assert!(!hosted_refuses("npm", &Method::POST));
        let resp = method_not_allowed(&Method::OPTIONS, HOSTED_ALLOW);
        assert_eq!(resp.headers()[header::ALLOW], "GET,HEAD,PUT,DELETE");
    }

    #[test]
    fn raw_directories_are_not_browsable() {
        assert!(is_directory_read("raw", &Method::GET, "/"));
        assert!(is_directory_read("raw", &Method::HEAD, "/dir/"));
        assert!(!is_directory_read("raw", &Method::GET, "/dir/f.txt"));
        assert!(!is_directory_read("raw", &Method::PUT, "/dir/"));
        assert!(!is_directory_read("maven2", &Method::GET, "/g/"));
        assert_eq!(NO_BROWSE, "You can\u{2019}t browse this way");
    }

    #[test]
    fn method_not_allowed_names_the_method() {
        let resp = method_not_allowed(&Method::PUT, "GET,HEAD");
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(resp.headers()[header::ALLOW], "GET,HEAD");
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "text/plain;charset=utf-8"
        );
    }

    #[test]
    fn raw_rewrites_reads_and_writes() {
        assert_eq!(
            native_target("raw", &Method::GET, "r", "/a/b.txt").unwrap(),
            "/general/r/a/b.txt"
        );
        assert_eq!(
            native_target("raw", &Method::HEAD, "r", "/a.txt").unwrap(),
            "/general/r/a.txt"
        );
        assert_eq!(
            native_target("raw", &Method::PUT, "r", "/a.txt").unwrap(),
            "/compat-generic/r/a.txt"
        );
        assert_eq!(
            native_target("raw", &Method::DELETE, "r", "/a.txt").unwrap(),
            "/compat-generic/r/a.txt"
        );
    }

    #[test]
    fn formats_map_onto_their_native_mounts() {
        let get = Method::GET;
        for (fmt, want) in [
            ("maven2", "/maven/r/g/a/1/a-1.jar"),
            ("npm", "/npm/r/g/a/1/a-1.jar"),
            ("apt", "/debian/r/g/a/1/a-1.jar"),
            ("yum", "/rpm/r/g/a/1/a-1.jar"),
            ("r", "/cran/r/g/a/1/a-1.jar"),
        ] {
            assert_eq!(
                native_target(fmt, &get, "r", "/g/a/1/a-1.jar").as_deref(),
                Some(want)
            );
        }
        assert_eq!(native_target("p2", &get, "r", "/x"), None);
        assert_eq!(
            native_target("docker", &get, "d", "/v2/lib/x/manifests/1").as_deref(),
            Some("/v2/d/lib/x/manifests/1")
        );
        assert_eq!(
            native_target("docker", &get, "d", "/v2/").as_deref(),
            Some("/v2/")
        );
        assert_eq!(native_target("docker", &get, "d", "/other"), None);
    }

    #[test]
    fn raw_writes_answer_without_a_body() {
        let ok = || StatusCode::OK.into_response();
        assert_eq!(
            translate("raw", &Method::PUT, "/repository/r/a", ok()).status(),
            StatusCode::CREATED
        );
        assert_eq!(
            translate("raw", &Method::DELETE, "/repository/r/a", ok()).status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            translate("raw", &Method::GET, "/repository/r/a", ok()).status(),
            StatusCode::OK
        );
    }

    #[test]
    fn native_errors_become_nexus_errors() {
        let r = translate(
            "raw",
            &Method::GET,
            "/repository/r/a",
            StatusCode::UNAUTHORIZED.into_response(),
        );
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert!(r.headers().contains_key(header::WWW_AUTHENTICATE));
        let r = translate(
            "raw",
            &Method::GET,
            "/repository/r/a",
            StatusCode::NOT_FOUND.into_response(),
        );
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert!(r.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain"));
        assert_eq!(
            repository_path("/repository/r/dir/a%20b.txt"),
            "/dir/a b.txt"
        );
        assert_eq!(repository_path("/repository/r"), "/");
        // A non-raw 404 body passes through for the format client.
        let r = translate(
            "npm",
            &Method::GET,
            "/repository/r/a",
            (StatusCode::NOT_FOUND, "x").into_response(),
        );
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
}
