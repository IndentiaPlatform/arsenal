//! The Artifactory content URL space: `/artifactory/<repo>/<path>` and the
//! package-client APIs under `/artifactory/api/{npm,pypi,docker}/<repo>/...`.
//!
//! Requests are not re-implemented here. The dispatcher rewrites the URL
//! ([`rewrite`]) and hands the request to an internal copy of the fork's own
//! native routes (the format routes with their visibility, quota and body
//! limit layers, the OCI registry, and the generic artifact deploy/delete).
//! Authentication, permissions, download gates and storage are therefore
//! exactly the native ones. What this layer adds is the Artifactory response
//! contract for repository content:
//!
//! - errors in the DEEP-REST-001 envelope `{"errors":[{status,message}]}`;
//! - a `401` that challenges with `Basic realm="Arsenal"`;
//! - `204` for a successful content `DELETE` (REQ-REPOS-027).
//!
//! Format-API responses (npm, pip, docker) are passed through untouched:
//! those clients speak their native protocol.
//!
//! These routes sit outside [`super::auth::compat_auth_middleware`] on
//! purpose: the native visibility middleware resolves the credential, so a
//! Basic password is verified once per request, not twice.

pub mod access;
pub mod copy;
pub mod curation;
pub mod deploy;
pub mod folder;
pub mod listing;
pub mod oci_admin;
pub mod oci_read;
pub mod policy;
pub mod rewrite;

use std::collections::HashSet;
use std::sync::Arc;

use axum::{
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, OriginalUri, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware,
    response::{IntoResponse, Response},
    routing::{any, put},
    Extension, Router,
};
use futures::StreamExt;
use tower::ServiceExt;

use crate::api::extractors::ExternalPathPrefix;
use crate::api::handlers::{maven, oci_v2, proxy_helpers, repositories};
use crate::api::middleware::auth::{repo_visibility_middleware, RepoVisibilityState};
use crate::api::middleware::tracing::CorrelationId;
use crate::api::middleware::upload_guard::{per_principal_upload_admission, UploadAdmission};
use crate::api::{SharedState, REPO_CACHE_TTL_SECS};
use crate::services::auth_service::AuthService;
use crate::services::quota::http as quota_http;

use super::auth::{unauthorized, CompatAuthState, AUTH_REQUIRED, REALM_CHALLENGE};
use super::error::ArtifactoryError;
use super::events::artifact as events;
use super::formats::hooks;
use crate::compat::cleanup::archive_entry;
use deploy::{CloneParts, DeployRouters, Exploded};
use policy::{RepoPolicy, VirtualRead};
use rewrite::{Parsed, Plan, RepoKind};

/// Largest error body the response translation reads to recover the native
/// message. Error bodies are small; a larger one keeps a generic message.
const ERROR_BODY_CAP: usize = 64 * 1024;

/// The native routes the dispatcher forwards to, as built by
/// `api::routes::create_router`.
pub struct Native {
    /// The format routes, with their visibility, quota and body-limit layers.
    pub format_routes: Router<SharedState>,
    /// The per-principal in-flight upload budget shared with every other
    /// upload surface (GHSA-9f9r-c4w8-rjv9).
    pub upload_admission: Arc<UploadAdmission>,
    /// The `/v2/token` login limiter, shared with the native `/v2/token`, so
    /// the Artifactory token realm spends the same password budget.
    pub token_rate_limit: Option<crate::api::middleware::rate_limit::LoginRateLimitState>,
}

/// The internal, fully-stated native router.
#[derive(Clone)]
struct NativeRouter(Router);

/// `/artifactory/*rest`. More specific compat routes (`api/repositories`,
/// `api/system/...`) win over this wildcard.
pub fn routes(state: &SharedState, native: Native) -> Router<SharedState> {
    let native = NativeRouter(native_router(state, native));
    super::replication::exec::install(state, native.0.clone());
    Router::new()
        .route("/artifactory/{*rest}", any(dispatch))
        .layer(Extension(native))
        .layer(Extension(super::yielded::Yielded::new(state)))
        .layer(Extension(CompatAuthState::new(state)))
}

pub(crate) fn native_router(state: &SharedState, native: Native) -> Router {
    let auth_service = Arc::new(AuthService::new(
        state.db.clone(),
        Arc::new(state.config.clone()),
    ));
    auth_service.register_for_global_flush();
    let vis_state = RepoVisibilityState {
        auth_service,
        db: state.db.clone(),
        repo_cache: state.repo_cache.clone(),
        repo_miss_cache: state.repo_miss_cache.clone(),
        permission_service: state.permission_service.clone(),
    };
    let upload_limit = state.config.max_upload_size_bytes;
    // The native upload handlers with no layers: the deploy route calls them
    // after passing the layer stack itself.
    let raw = Router::new()
        .nest("/maven", maven::router())
        .nest(
            rewrite::GENERIC_WRITE_PREFIX,
            Router::new().route("/{repo_key}/{*path}", put(repositories::upload_artifact)),
        )
        .with_state(state.clone());
    let routers = DeployRouters {
        raw,
        read: native.format_routes.clone().with_state(state.clone()),
    };
    // The content deploy and the generic delete, behind the same layer stack
    // the format routes carry. Layered outside the nest, like the format
    // routes: the visibility middleware reads the repository key from the
    // second segment of the full path.
    let generic_writes = Router::new()
        .nest(
            rewrite::GENERIC_WRITE_PREFIX,
            Router::new().route(
                "/{repo_key}/{*path}",
                put(repositories::upload_artifact).delete(repositories::delete_artifact),
            ),
        )
        .nest(
            rewrite::DEPLOY_PREFIX,
            Router::new()
                .route("/{repo_key}/{*path}", put(deploy::deploy))
                .layer(Extension(routers)),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            quota_http::upload_admission,
        ))
        .layer(middleware::from_fn_with_state(
            native.upload_admission,
            per_principal_upload_admission,
        ))
        .layer(middleware::from_fn_with_state(
            vis_state,
            repo_visibility_middleware,
        ))
        .layer(if upload_limit == 0 {
            DefaultBodyLimit::disable()
        } else {
            DefaultBodyLimit::max(upload_limit as usize)
        });
    // The registry, as mounted at `/v2`, with the same `/v2/token` login
    // limiter (the Artifactory token realm forwards to `/v2/token`).
    let registry = oci_v2::router(native.token_rate_limit)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            quota_http::upload_admission,
        ))
        .layer(middleware::from_fn_with_state(
            state.transfer_meter.clone(),
            quota_http::transfer_meter,
        ));
    native
        .format_routes
        .merge(generic_writes)
        .route("/v2/", oci_v2::version_check_handler())
        .nest("/v2", registry)
        .fallback(|| async { ArtifactoryError::not_found("Not Found").into_response() })
        .with_state(state.clone())
}

async fn dispatch(
    State(state): State<SharedState>,
    Extension(NativeRouter(native)): Extension<NativeRouter>,
    Extension(auth): Extension<CompatAuthState>,
    Extension(yielded): Extension<super::yielded::Yielded>,
    request: Request,
) -> Response {
    // Plan 12.5: `OPTIONS` of the registered content-space write routes.
    if let Some(response) = super::platform::ui::writes::content_options(&request) {
        return response;
    }
    let path = request.uri().path().to_string();
    let rest = path
        .strip_prefix("/artifactory/")
        .unwrap_or_default()
        .to_string();
    if super::yielded::claims(&rest) {
        // Review C4: paths another wave may also register. Rebuilt so the
        // wildcard's `rest` parameter does not reach the inner extractors.
        return match rebuild(request, &path) {
            Ok(request) => yielded.serve(request).await,
            Err(refusal) => refusal,
        };
    }
    match rewrite::parse(&rest) {
        Parsed::Root => ArtifactoryError::not_found("Not Found").into_response(),
        Parsed::OtherApi => {
            if let Some(target) = rest
                .strip_prefix("api/zap/")
                .filter(|_| request.method() == Method::POST)
            {
                // REQ-PROXY-023.
                let target = target.to_string();
                return super::cache::zap(&state, &auth, request, &target).await;
            }
            if let Some(r) = rest
                .strip_prefix(super::build_deploy::REDIRECT_PREFIX)
                .filter(|r| request.method() == Method::PUT && (r.is_empty() || r.starts_with('/')))
            {
                // REQ-AF-BUILDS-025.
                let r = r.to_string();
                return super::build_deploy::redirect(&state, &auth, request, &r).await;
            }
            if let Some(op) = rest
                .strip_prefix("api/build_cleanup")
                .and_then(|r| super::build_cleanup::op(request.method(), r))
            {
                // REQ-AF-BUILDS-022/037.
                return super::build_cleanup::serve(&state, &auth, native, request, op).await;
            }
            if let Some(verb) = rest
                .strip_prefix("api/build")
                .and_then(|r| super::builds_api::verb(request.method(), r, request.uri().query()))
            {
                // REQ-AF-BUILDS-005/006/008/009/010/024.
                return super::builds_api::serve(&state, &auth, native, request, verb).await;
            }
            if let Some(api) = rest
                .strip_prefix("api/build")
                .filter(|r| r.is_empty() || r.starts_with('/'))
            {
                // REQ-CLI-033..038.
                let api = api.to_string();
                return super::builds::serve(&state, &auth, native, request, &api).await;
            }
            if let Some((key, p)) = rest
                .strip_prefix("api/download/")
                .filter(|_| matches!(*request.method(), Method::GET | Method::HEAD))
                .and_then(|r| r.split_once('/'))
            {
                // REQ-AF-STORAGE-007: the download API is the content URL,
                // served in place; an unknown key is the original's `404`
                // (REQ-ACCESS-08x, `access.sh` read table).
                let (key, p) = (key.to_string(), p.to_string());
                if lookup(&state, &decode(&key)).await.is_none() {
                    return ArtifactoryError::not_found(download_missing(&key, &p)).into_response();
                }
                return content(&state, &auth, native, request, &key, &p).await;
            }
            if let Some(tf) = rest.strip_prefix("api/terraform/") {
                // REQ-AF-STORAGE-027/028, REQ-AF-SEARCH-036.
                let tf = tf.to_string();
                return super::formats_ext::terraform::serve(&state, &auth, native, request, &tf)
                    .await;
            }
            if let Some((key, extra)) = rest
                .strip_prefix("api/pods/")
                .and_then(|p| super::formats_ext::pods::classify(request.method(), p))
            {
                // REQ-AF-STORAGE-033/042.
                return super::formats_ext::pods::serve(
                    &state, &auth, native, request, &key, extra,
                )
                .await;
            }
            if let Some(key) = rest
                .strip_prefix("api/nimmodel/")
                .and_then(|p| super::formats_ext::nimmodel::orgs_key(request.method(), p))
            {
                // REQ-AF-STORAGE-032.
                return super::formats_ext::nimmodel::serve(&state, &auth, request, &key).await;
            }
            if let Some(key) = rest
                .strip_prefix("api/nuget/")
                .and_then(|p| super::formats_ext::nuget_push::push_key(request.method(), p))
            {
                // REQ-AF-BUILDS-029.
                return super::formats_ext::nuget_push::serve(&state, &auth, native, request, &key)
                    .await;
            }
            if let Some((key, sub)) = rest
                .strip_prefix("api/pub/")
                .and_then(super::formats_ext::pub_semver::split)
            {
                // REQ-AF-BUILDS-028.
                let (key, sub) = (key.to_string(), sub.to_string());
                return super::formats_ext::pub_semver::serve(
                    &state, &auth, native, request, &key, &sub,
                )
                .await;
            }
            if let Some((op, src)) = rest.strip_prefix("api/").and_then(copy::Op::parse) {
                return copy::serve(&state, &auth, native, request, op, src).await;
            }
            other_api(&request, &path)
        }
        Parsed::FormatApi { format, key, rest } => {
            if format == rewrite::FormatApi::Pypi
                && super::formats_ext::pypi_xmlrpc::is_call(
                    request.method(),
                    request.headers(),
                    rest,
                )
            {
                // REQ-AF-STORAGE-031: legacy XML-RPC on the simple endpoint.
                let plan = Plan::Forward {
                    path: format!("/pypi/{key}/pypi"),
                    content: false,
                };
                return realm_challenge(format, forward_plan(native, request, plan).await);
            }
            // Plan 12.4: docker helpers, npm logout, PyPI user/scope form.
            use super::platform::client_api::{self as client, Intercept};
            let scoped;
            let (mut request, rest) =
                match client::intercept(&state, &auth, format, key, rest, request).await {
                    Intercept::Done(response) => return response,
                    Intercept::Content { request, key, path } => {
                        let request = client::content_request(request, &key, &path);
                        let response = content(&state, &auth, native, request, &key, &path).await;
                        return client::scope_missing(response, &key, &path);
                    }
                    Intercept::Rest(request, r) => {
                        scoped = r;
                        (request, scoped.as_str())
                    }
                    Intercept::Pass(request) => (request, rest),
                };
            if let Some(prefix) = format.external_prefix() {
                request.extensions_mut().insert(ExternalPathPrefix(prefix));
            }
            let pypi_upload =
                format == rewrite::FormatApi::Pypi && request.method() == Method::POST;
            // REQ-PYPI-035: an upload to a virtual lands in its default
            // deployment repository.
            // REQ-OCI-041: so does a container push.
            let docker_push = format == rewrite::FormatApi::Docker
                && rest
                    .strip_prefix("v2/")
                    .is_some_and(|r| super::oci_virtual::is_push(request.method(), r));
            let deploy_key = if pypi_upload || docker_push {
                virtual_deploy_target(&state, &decode(key)).await
            } else {
                None
            };
            let deploy_key = deploy_key.map(|k| urlencoding::encode(&k).into_owned());
            let key = deploy_key.as_deref().unwrap_or(key);
            if format == rewrite::FormatApi::Docker && super::formats_ext::docker_v1::is_v1(rest) {
                // REQ-AF-STORAGE-038: Registry V1 is refused on a V2 repository.
                use crate::api::middleware::auth::{
                    extract_token, try_resolve_auth_outcome, AuthOutcome,
                };
                let user = match try_resolve_auth_outcome(
                    &auth.auth_service,
                    extract_token(&request),
                    true,
                )
                .await
                {
                    AuthOutcome::Resolved(u) => Some(u),
                    _ => None,
                };
                let repo = decode(key);
                let v1 = super::formats_ext::docker_v1::refuse(&state, user.as_ref(), &repo);
                if let Some(r) = v1.await {
                    return r;
                }
            }
            if format == rewrite::FormatApi::Docker && super::oci::is_token_path(rest) {
                if let Some(uri) = super::oci::token_request(request.uri()) {
                    *request.uri_mut() = uri;
                }
            }
            if format == rewrite::FormatApi::Docker {
                // REQ-OCI-032/042: the multi-arch delete and promotion APIs.
                match oci_admin::DockerApi::classify(request.method(), rest) {
                    Some(oci_admin::DockerApi::Promote) => {
                        return oci_admin::promote(&state, native, request, &decode(key)).await
                    }
                    Some(oci_admin::DockerApi::Delete) => {
                        return oci_admin::delete_api(&state, native, request, &decode(key)).await
                    }
                    None => {}
                }
            }
            if format == rewrite::FormatApi::Docker
                && request.method() == Method::GET
                && super::oci::is_catalog_path(rest)
            {
                // REQ-OCI-010/029: the per-repository catalog.
                let key = decode(key);
                let (target, page) = super::oci::catalog_target(&key, request.uri().query());
                *request.uri_mut() = Uri::from_static("/v2/_catalog");
                let plan = Plan::Forward {
                    path: target,
                    content: false,
                };
                let response = forward_plan(native, request, plan).await;
                return super::oci::finish_catalog(response, &key, page).await;
            }
            if format != rewrite::FormatApi::Docker {
                let repo = decode(key);
                let blocked = crate::compat::scan::blocking::refuse_api(
                    &state,
                    request.method(),
                    &repo,
                    rest,
                );
                if let Some(r) = blocked.await {
                    return r;
                }
            } // H6
            if format == rewrite::FormatApi::Npm {
                if let Some(extra) = super::formats_ext::npm::classify(request.method(), key, rest)
                {
                    // REQ-AF-STORAGE-029/036/037.
                    let response =
                        super::formats_ext::npm::serve(&state, &auth, native, request, key, extra)
                            .await;
                    return realm_challenge(format, response);
                }
            }
            let plan = rewrite::plan_format_api(format, key, rest);
            if format == rewrite::FormatApi::Npm {
                if let Some(r) = crate::compat::later::format_ops::npm_local_audit(
                    &state,
                    request.method(),
                    key,
                    rest,
                )
                .await
                {
                    return r;
                } // H19
                if let Some(ep) = super::npm_api::classify(request.method(), key, rest) {
                    let target = match &plan {
                        Plan::Forward { path, .. } => path.clone(),
                        Plan::Refuse(..) => String::new(),
                    };
                    let response =
                        super::npm_api::serve(&state, &auth, native, request, key, ep, |r| {
                            rebuild(r, &target)
                        })
                        .await;
                    return realm_challenge(format, response);
                }
            }
            if format == rewrite::FormatApi::Pypi
                && request.method() == Method::POST
                && rest.trim_end_matches('/') == "reindex"
            {
                // REQ-PYPI-027.
                return super::npm_api::reindex(
                    &state,
                    &auth,
                    request,
                    key,
                    "pypi",
                    super::pypi::is_pypi,
                )
                .await;
            }
            let npm_write = format == rewrite::FormatApi::Npm && request.method() == Method::PUT;
            if pypi_upload {
                request
                    .extensions_mut()
                    .insert(super::pypi::ArtifactoryUpload);
            }
            if format == rewrite::FormatApi::Pypi && !pypi_upload {
                crate::compat::later::misc::pypi_simple_accept(&state, rest, request.headers_mut())
                    .await; // H16
            }
            let method = request.method().clone();
            let response = realm_challenge(format, forward_plan(native, request, plan).await);
            if format == rewrite::FormatApi::Pypi && !pypi_upload {
                // REQ-PYPI-011/013/016: relative index hrefs, checksum headers.
                let response =
                    super::pypi::finish_read(&state.db, &method, &decode(key), rest, response)
                        .await;
                let response = crate::compat::later::misc::pypi_simple_title(rest, response).await; // H16
                super::pypi::add_cache_checksum(
                    &state.db,
                    state.proxy_service.as_deref(),
                    &method,
                    &decode(key),
                    rest,
                    response,
                )
                .await
            } else if npm_write {
                npm_publish_refusal(response)
            } else if pypi_upload {
                // REQ-PYPI-008: upload refusals use the Artifactory error envelope.
                translate(&Method::POST, response).await
            } else {
                response
            }
        }
        Parsed::Content { key, path: p } => content(&state, &auth, native, request, key, p).await,
    }
}

/// The default deployment repository of the virtual `key`, when it is an
/// unblacked-out virtual with one; `None` for anything else (the native route
/// then answers as before).
pub(crate) async fn virtual_deploy_target(state: &SharedState, key: &str) -> Option<String> {
    policy::load(&state.db, key)
        .await
        .filter(|p| p.is_virtual() && !p.blacked_out)
        .and_then(|p| p.default_deploy)
}

/// REQ-NPM-011: Artifactory refuses a publish of an existing `name@version`
/// with `403`; the native handler answers `409`. The body passes through.
fn npm_publish_refusal(mut response: Response) -> Response {
    if response.status() == StatusCode::CONFLICT {
        *response.status_mut() = StatusCode::FORBIDDEN;
    }
    response
}

/// A format-API `401` carries Artifactory's one Basic challenge instead of the
/// native `Basic`/`Bearer`/`Cargo` set (REQ-NPM-010). The body passes through.
fn realm_challenge(format: rewrite::FormatApi, mut response: Response) -> Response {
    if format.basic_challenge() && response.status() == StatusCode::UNAUTHORIZED {
        let headers = response.headers_mut();
        headers.remove(header::WWW_AUTHENTICATE);
        headers.insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static(REALM_CHALLENGE),
        );
    }
    response
}

/// Forward `/artifactory/api/npm/<key>/<rest>` to the native npm handler
/// (for [`super::formats_ext::npm`]).
pub(crate) async fn forward_npm(
    native: Router,
    request: Request,
    key: &str,
    rest: &str,
) -> Response {
    let format = rewrite::FormatApi::Npm;
    let plan = rewrite::plan_format_api(format, key, rest);
    realm_challenge(format, forward_plan(native, request, plan).await)
}

/// Forward a request to the native path `target` (for
/// [`super::formats_ext`]); not a content response.
pub(crate) async fn forward_native(native: Router, request: Request, target: &str) -> Response {
    let plan = Plan::Forward {
        path: target.to_string(),
        content: false,
    };
    forward_plan(native, request, plan).await
}

/// Forward a request along a plan; content responses get the Artifactory
/// contract.
pub(crate) async fn forward_plan(native: Router, request: Request, plan: Plan) -> Response {
    match plan {
        Plan::Refuse(status, message) => ArtifactoryError::new(status, message).into_response(),
        Plan::Forward {
            path: target,
            content,
        } => {
            let method = request.method().clone();
            let headers = request.headers().clone();
            let forwarded = match rebuild(request, &target) {
                Ok(r) => r,
                Err(resp) => return resp,
            };
            let response = match native.oneshot(forwarded).await {
                Ok(r) => r,
                Err(never) => match never {},
            };
            if content {
                translate(&method, response).await
            } else {
                ranged(&method, &headers, response)
            }
        }
    }
}

/// The repositories a read of `target` can touch, for
/// [`access::prepare`]: the repository itself and, for a `<remote>-cache`
/// alias, its remote. `None` (decide the grant whatever the read) when the
/// native route may reach further: a virtual it resolves itself, or a
/// repository whose rules could not be loaded.
fn read_scope(
    target: &str,
    repo: Option<&RepoKind>,
    rules: Option<&RepoPolicy>,
    cache_of: Option<&RepoKind>,
) -> Option<Vec<String>> {
    let virtual_read = match (repo, rules) {
        (Some(_), None) => true,
        (_, Some(r)) => r.is_virtual(),
        (None, None) => false,
    } || [repo, cache_of]
        .into_iter()
        .flatten()
        .any(|k| k.repo_type == "virtual");
    if virtual_read {
        return None;
    }
    Some(
        std::iter::once(target.to_string())
            .chain(rewrite::cache_base(target).map(str::to_string))
            .collect(),
    )
}

/// Honour the client's `Range` on a format API read the native route served
/// whole (PyPI and npm downloads answer `200` with every byte). Anything but a
/// complete `200` of known length, an already ranged answer included, passes
/// through unchanged.
fn ranged(method: &Method, headers: &HeaderMap, response: Response) -> Response {
    if !matches!(*method, Method::GET | Method::HEAD) || !headers.contains_key(header::RANGE) {
        return response;
    }
    let is_head = *method == Method::HEAD;
    proxy_helpers::apply_range_to_streamed_serve(response, headers, is_head)
        .unwrap_or_else(|refused| refused)
}

/// Marks the internal requests of a copy or move ([`copy`]): their files
/// are written as stored, so a file named like a checksum sidecar is
/// deployed, not taken as the client checksum of its base file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InternalCopy;

/// `/artifactory/<key>/<path>`: the repository rules the native routes do
/// not know (virtual deployment target, include/exclude patterns, blackout,
/// virtual members skipped by those rules), the native route, then the
/// deploy and download contract.
pub(crate) async fn content(
    state: &SharedState,
    auth: &CompatAuthState,
    native: Router,
    mut request: Request,
    key: &str,
    raw_path: &str,
) -> Response {
    let method = request.method().clone();
    let is_put = method == Method::PUT;
    let declared = deploy::Declared::from_headers(request.headers()).unwrap_or_default();
    // Plan 3.6 (REQ-AF-STORAGE-010): GET/HEAD carry matrix parameters too.
    let is_read = matches!(method, Method::GET | Method::HEAD);
    let (mut clean, props) = if is_put || (is_read && raw_path.contains(';')) {
        deploy::split_matrix(raw_path)
    } else {
        (raw_path.to_string(), Vec::new())
    };
    let mut path = decode(&clean);
    let mut target = decode(key);
    if let Some(r) = crate::compat::later::signed_url::admit(
        state,
        auth,
        &mut request,
        &format!("{target}/{path}"),
    )
    .await
    {
        return r;
    } // H3
    if crate::compat::later::webdav::is_propfind(&method) {
        return crate::compat::later::webdav::serve(state, auth, request, &target, &path).await;
    } // H2
    let mut repo = lookup(state, &target).await;
    if is_put && repo.is_some() && super::build_deploy::is_build_repo(state, &target).await {
        // REQ-AF-BUILDS-025: a build-info file registers the run.
        return super::build_deploy::deploy(state, auth, request, &target, &path).await;
    }
    // REQ-INTEGRATIONS-030: `[RELEASE]` resolves to the newest release.
    (path, clean) =
        super::maven_release::apply(&state.db, &method, repo.as_ref(), &target, path, clean).await;
    if method == Method::DELETE && repo.is_none() {
        // REQ-PROXY-024: a delete in `<remote>-cache` evicts the cached copy.
        if let Some(base) = rewrite::cache_base(&target) {
            if let Some(done) = super::cache::delete(state, auth, &mut request, base, &path).await {
                return done;
            }
        }
    }
    let mut rules = match repo {
        Some(_) => policy::load(&state.db, &target).await,
        None => None,
    };
    // R22: the virtuals whose curation a native virtual read answers to.
    let mut virtual_gates: Option<Vec<String>> = None;
    if let Some(virt) = rules.as_ref().filter(|r| r.is_virtual() && !r.blacked_out) {
        if is_put {
            // REQ-REPOS-035: a virtual deploys into its default deployment
            // repository, and refuses the deploy without one.
            let Some(dest) = virt.default_deploy.clone() else {
                return ArtifactoryError::new(
                    StatusCode::METHOD_NOT_ALLOWED,
                    format!("Virtual repository '{target}' has no default deployment repository"),
                )
                .into_response();
            };
            repo = lookup(state, &dest).await;
            rules = policy::load(&state.db, &dest).await;
            target = dest;
        } else if matches!(method, Method::GET | Method::HEAD) {
            let (read, nested) = virtual_read(state, virt, &path).await;
            let gated: Vec<String> = std::iter::once(target.clone()).chain(nested).collect();
            if let VirtualRead::Members(members) = read {
                // R22: the virtual's own include/exclude patterns hold before
                // its members are walked, as on the native resolution below.
                if let Some(refusal) = refuse(virt, &method, &path) {
                    return refusal;
                }
                let reads: Vec<String> = members.iter().cloned().chain([target.clone()]).collect();
                let grant =
                    match access::prepare(state, auth, &mut request, &path, Some(&reads)).await {
                        Ok(g) => g.unwrap_or_default(),
                        Err(refusal) => return refusal,
                    };
                let format = repo.as_ref().map(|r| r.format.clone()).unwrap_or_default();
                let (parts, body) = request.into_parts();
                let gate =
                    curation::virtual_gate(state, auth, &grant, &parts, &gated, &format, &path);
                if let Some(refusal) = gate.await {
                    return refusal;
                }
                let request = Request::from_parts(parts, body);
                let resp = grant
                    .scope(read_members(state, native, request, &members, &clean))
                    .await;
                return hooks::after_read(state, &target, &path, resp).await; // H14
            }
            virtual_gates = Some(gated);
        }
    }
    if let Some(refusal) = rules.as_ref().and_then(|r| refuse(r, &method, &path)) {
        return refusal;
    }
    if let Some(r) = is_put
        .then(|| crate::compat::later::paths::refuse_deploy(&target, &path))
        .flatten()
    {
        return r;
    } // H4
    if let Some(r) =
        crate::compat::lifecycle::guard::before_content(state, &target, &path, &method).await
    {
        return r;
    }
    let cache_of = match (&repo, rewrite::cache_base(&target)) {
        (None, Some(b)) => lookup(state, b).await,
        _ => None,
    };
    let reads = read_scope(&target, repo.as_ref(), rules.as_ref(), cache_of.as_ref());
    let mut grant = match access::prepare(state, auth, &mut request, &path, reads.as_deref()).await
    {
        Ok(g) => g.unwrap_or_default(),
        Err(refusal) => return refusal,
    };
    if let Some(r) = crate::compat::scan::blocking::refuse(state, &method, &target, &path).await {
        return r;
    } // H5
    if let (Some(gated), Some(kind)) = (virtual_gates.as_deref(), repo.as_ref()) {
        // R22: the generic route a compat npm/pypi read goes through applies
        // no curation of its own, so the virtual's is decided here too.
        let (parts, body) = request.into_parts();
        let gate = curation::virtual_gate(state, auth, &grant, &parts, gated, &kind.format, &path);
        if let Some(refusal) = gate.await {
            return refusal;
        }
        request = Request::from_parts(parts, body);
    }
    // REQ-AF-CLEANUP-015: an entry of a stored zip, after the grant and the
    // curation gate, and only once the native route lets the caller read
    // the archive itself (visibility, repository permission, path grant).
    if let Some((archive, _)) =
        archive_entry::split(&path).filter(|_| matches!(method, Method::GET | Method::HEAD))
    {
        let (parts, body) = request.into_parts();
        let probe = archive_probe(&parts, &target, archive, repo.as_ref(), cache_of.as_ref());
        request = Request::from_parts(parts, body);
        let seen = grant
            .clone()
            .scope(forward_plan(native.clone(), probe.0, probe.1))
            .await;
        let seen = access::known_repo_refusal(&grant, &Method::HEAD, &target, archive, seen);
        if !seen.status().is_success() {
            return archive_entry::refusal(seen, &path);
        }
        if let Some(r) = archive_entry::serve(state, &target, &path, &method).await {
            return r;
        }
    }

    // H10 / H13: format refusals, path rewrites and format reads.
    if is_put {
        let requested = path.clone();
        if let Some(r) = hooks::before_deploy(state, &target, &mut path, &props).await {
            return r;
        }
        if path != requested {
            // The deploy lands at the rewritten path: its path-scoped grant
            // is the one the native write is decided under, and the lifecycle
            // guard (checked above on the requested path) decides it again.
            if let Some(r) =
                crate::compat::lifecycle::guard::before_content(state, &target, &path, &method)
                    .await
            {
                return r;
            }
            grant = grant.for_path(&path);
        }
        clean = hooks::reencode(&clean, &path);
    } else if let Some(r) = hooks::before_read(state, &target, &method, &path).await {
        return r;
    }
    let rt = repo.as_ref().map(|r| r.repo_type.as_str());
    if let Some(r) =
        crate::compat::workers::service::hooks::before_content(state, &request, rt, &target, &path)
            .await
    {
        return r;
    } // H31

    if method == Method::DELETE
        && repo.as_ref().is_some_and(|r| {
            r.repo_type == "local" && super::oci_storage::is_container_format(&r.format)
        })
    {
        // REQ-OCI-033: a container repository's tree is the synthetic image
        // layout; its folders are tags.
        return oci_admin::delete_folder(state, auth, native, request, &grant, &target, &path)
            .await;
    }
    // REQ-JF-CLI-018: the Artifactory layout of a container repository
    // (`<image>/<tag>/manifest.json`, `sha256__<hex>`) is read from the
    // registry objects.
    if repo
        .as_ref()
        .is_some_and(|r| super::oci_storage::is_container_format(&r.format))
    {
        let (parts, body) = request.into_parts();
        let read = oci_read::serve(state, &native, &parts, repo.as_ref(), &target, &path);
        if let Some(done) = grant.clone().scope(read).await {
            return done;
        }
        request = Request::from_parts(parts, body);
    }
    // The matrix check, the folder index and the checksum sidecars answer
    // before the native route checks permissions, so they run only for a
    // caller who may read (or for a sidecar PUT, write) the path; anyone
    // else gets the native route's own refusal (C1-C3 of the wave-core
    // review: no anonymous index, digest or property oracle).
    let local = repo.as_ref().is_some_and(|r| r.repo_type == "local");
    let internal = request.extensions().get::<InternalCopy>().is_some();
    let matrix_check = is_read && local && !props.is_empty();
    let html = listing::wants_html(request.headers());
    let extras = listing::intercepts(&method, repo.as_ref(), raw_path, &path, html);
    let mut authorised = false;
    // The caller an index of a non-local repository is listed for.
    let mut viewer = None;
    if matrix_check || extras {
        let (parts, body) = request.into_parts();
        let action = if is_put { "write" } else { "read" };
        authorised = access::may_content(state, auth, &grant, &parts, &target, action, &path).await;
        if authorised && extras && !is_put {
            viewer = access::caller(auth, &grant, &parts).await.ok().flatten();
        }
        request = Request::from_parts(parts, body);
    }
    if matrix_check && authorised {
        let matrix = super::storage_ext::metadata::check_download(state, &target, &path, &props);
        if let Some(refusal) = matrix.await {
            return refusal;
        }
    }
    // Plan 3.5 (REQ-AF-STORAGE-006/008): folder index and checksum sidecars.
    if extras && authorised && !internal {
        if let Some(done) = listing::read(
            state,
            &method,
            repo.as_ref(),
            &target,
            raw_path,
            &path,
            html,
            viewer.as_ref(),
        )
        .await
        {
            return done;
        }
    }
    if is_put && extras && authorised && !internal {
        request = match listing::put_sidecar(state, repo.as_ref(), &target, &path, request).await {
            Ok(done) => return done,
            Err(request) => *request,
        };
    }
    let declared_sums = is_put
        .then(|| deploy::Declared::from_headers(request.headers()).ok())
        .flatten();
    let repo_type = repo.as_ref().map(|r| r.repo_type.as_str());
    let base = artifactory_base(request.headers(), request.uri());
    let quiet = request.extensions().get::<events::Quiet>().is_some();
    let replicated = request.headers().contains_key("x-arsenal-file-replication");
    // Prepared before the self-upstream fill below: the watch raises
    // `artifact.cached` only for a path the remote's cache does not yet hold
    // (REQ-INTEGRATIONS-008).
    let mut watch = events::Watch::prepare(
        state,
        quiet,
        &method,
        &target,
        &path,
        repo.as_ref(),
        cache_of.as_ref(),
    )
    .await;
    if let Some(done) =
        super::self_upstream::before_read(state, &method, repo_type, &target, &path).await
    {
        return done;
    }
    let target_enc = urlencoding::encode(&target).into_owned();
    let plan = rewrite::plan_content(
        &method,
        &target_enc,
        &clean,
        repo.as_ref(),
        cache_of.as_ref(),
    );
    // REQ-CLI-030: a DELETE the native route does not find may name a folder.
    let (parts, body) = request.into_parts();
    let folder_retry = (method == Method::DELETE)
        .then(|| folder::folder_of(&path))
        .flatten()
        .map(|f| (f, parts.clone_without_body()));
    let metadata_retry = (method == Method::DELETE
        && crate::formats::maven::MavenHandler::is_metadata(&path)
        && repo.as_ref().is_some_and(|r| r.repo_type == "local"))
    .then(|| parts.clone_without_body());
    let delete_parts = (method == Method::DELETE).then(|| parts.clone_without_body());
    let request = Request::from_parts(parts, body);
    let response = grant
        .clone()
        .scope(forward_plan(native.clone(), request, plan))
        .await;
    let mut response = access::known_repo_refusal(&grant, &method, &target, &path, response);
    let status = response.status();
    let caller = grant.caller.as_ref().map(|c| c.principal());
    watch.finish(state, caller, &base, status).await;
    // A verbatim-stored `maven-metadata.xml` has no artifact row (JVM-021).
    if let Some(parts) = metadata_retry.filter(|_| status == StatusCode::NOT_FOUND) {
        let user = match access::caller(auth, &grant, &parts).await {
            Ok(user) => user,
            Err(refusal) => return refusal,
        };
        if let Some(done) =
            super::maven::delete_stored_metadata(state, user.as_ref(), &grant, &target, &path).await
        {
            hooks::after_delete(state, &target, &path).await; // H16
            return done;
        }
    }
    let local = repo.as_ref().filter(|r| r.repo_type == "local");
    if let (Some(parts), Some(kind)) = (delete_parts.filter(|_| status.is_success()), local) {
        // Plan 3.8 (REQ-AF-STORAGE-014): the soft-deleted file's properties
        // move to the trash, with the `trash.*` keys.
        let user = access::caller(auth, &grant, &parts).await.ok().flatten();
        super::storage_ext::trash::on_delete(state, &target, &kind.repo_type, &path, user.as_ref())
            .await;
    }
    if let Some((f, parts)) = folder_retry.filter(|_| folder::may_be_folder(status, repo.as_ref()))
    {
        let kind = repo.as_ref().expect("may_be_folder implies a repository");
        let user = match access::caller(auth, &grant, &parts).await {
            Ok(user) => user,
            Err(refusal) => return refusal,
        };
        let deleted = folder::delete(
            state,
            native,
            &parts,
            user.as_ref(),
            &grant,
            &target,
            kind,
            &f,
        )
        .await;
        if let Some(done) = deleted {
            if done.status().is_success() {
                hooks::after_delete(state, &target, &path).await; // H16
            }
            return done;
        }
    }
    if method == Method::DELETE && status.is_success() {
        hooks::after_delete(state, &target, &path).await; // H16
    }
    if is_put && status.is_success() {
        if let Some(r) = hooks::deployed(state, &target, &path, &declared).await {
            return r; // H11, H12
        }
        if response.extensions().get::<Exploded>().is_some() {
            return StatusCode::OK.into_response();
        }
        if !props.is_empty() {
            if let Err(e) = deploy::set_properties(&state.db, &target, &path, &props).await {
                tracing::warn!(error = %e, "Deploy properties could not be stored");
            }
        }
        if !replicated && repo.as_ref().is_some_and(|r| r.repo_type == "local") {
            super::replication::exec::on_deploy(state, &target, &path);
        }
        if let Some(sums) = &declared_sums {
            listing::record_declared(state, &target, &path, sums).await;
        }
        if let Some(item) = deploy::find_item(state, &target, &path).await {
            watch.deployed(state, caller, &base, &target, &item).await;
            let body = deploy::created_body(&base, &target, &item);
            let location = body["downloadUri"].as_str().unwrap_or_default().to_string();
            let mut out = (StatusCode::CREATED, axum::Json(body)).into_response();
            if let Ok(v) = HeaderValue::from_str(&location) {
                out.headers_mut().insert(header::LOCATION, v);
            }
            return out;
        }
    } else if status == StatusCode::OK
        && matches!(method, Method::GET | Method::HEAD)
        && repo.as_ref().is_some_and(|r| r.repo_type != "virtual")
    {
        deploy::add_download_headers(state, &target, &path, response.headers_mut()).await;
        listing::etag_sha1(response.headers_mut());
    }
    if matches!(method, Method::GET | Method::HEAD) {
        response = hooks::after_read(state, &target, &path, response).await; // H14
        response =
            crate::compat::formats::smart::after_read(state, &target, &method, &path, response)
                .await;
    }
    let remote_hard_fail = rules
        .as_ref()
        .filter(|r| r.is_remote())
        .map(|r| r.hard_fail);
    soft_fail(&method, remote_hard_fail, response).await
}

/// REQ-PROXY-026: on a remote read whose upstream cannot be reached (the
/// native `502`/`503`/`504`), `hardFail: false` answers `404` with the
/// failure named in the body; `hardFail: true` keeps the server error.
/// `remote_hard_fail` is `None` for anything but a remote.
async fn soft_fail(
    method: &Method,
    remote_hard_fail: Option<bool>,
    response: Response,
) -> Response {
    let status = response.status();
    let upstream_failure = matches!(
        status,
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT
    );
    if remote_hard_fail != Some(false)
        || !upstream_failure
        || !matches!(*method, Method::GET | Method::HEAD)
    {
        return response;
    }
    let message = read_capped(response.into_body())
        .await
        .and_then(|b| error_message(&b))
        .unwrap_or_else(|| "Failed to fetch from upstream".to_string());
    let out = ArtifactoryError::not_found(format!("{message} ({status})")).into_response();
    if *method == Method::HEAD {
        let (mut parts, _) = out.into_parts();
        parts.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::empty());
    }
    out
}

/// REQ-REPOS-037/038: a blacked-out repository answers `404` to everything;
/// a path outside the include/exclude patterns is `404` to a read and `409`
/// to a deploy.
fn refuse(rules: &RepoPolicy, method: &Method, path: &str) -> Option<Response> {
    if rules.blacked_out {
        return Some(
            ArtifactoryError::not_found(format!("Repository '{}' is blacked out", rules.key))
                .into_response(),
        );
    }
    if rules.allows(path) {
        return None;
    }
    let status = match *method {
        Method::GET | Method::HEAD => StatusCode::NOT_FOUND,
        Method::PUT => StatusCode::CONFLICT,
        _ => return None,
    };
    let message = format!(
        "The path '{path}' is not accepted by the include/exclude patterns of repository '{}'",
        rules.key
    );
    let resp = ArtifactoryError::new(status, message).into_response();
    Some(if *method == Method::HEAD {
        let (parts, _) = resp.into_parts();
        Response::from_parts(parts, Body::empty())
    } else {
        resp
    })
}

/// A virtual read some member's rules restrict: try the eligible members in
/// order and answer with the first that has the path.
/// How the compat layer answers a virtual read: the member walk plus a
/// cache probe of the remotes whose position depends on it.
/// Also yields the nested virtuals the walk went through.
async fn virtual_read(
    state: &SharedState,
    virt: &RepoPolicy,
    path: &str,
) -> (VirtualRead, Vec<String>) {
    let mut walk = policy::virtual_walk(&state.db, virt, path).await;
    let nested = std::mem::take(&mut walk.virtuals);
    let mut cached = HashSet::new();
    if let Some(proxy) = state.proxy_service.as_ref() {
        for key in policy::remotes_to_probe(&walk.leaves) {
            if proxy
                .is_cache_fresh(key, path.trim_start_matches('/'))
                .await
            {
                cached.insert(key.to_string());
            }
        }
    }
    (policy::plan_read(walk, &cached), nested)
}

async fn read_members(
    state: &SharedState,
    native: Router,
    request: Request,
    members: &[String],
    clean: &str,
) -> Response {
    let method = request.method().clone();
    let (parts, _) = request.into_parts();
    for member in members {
        let kind = lookup(state, member).await;
        let plan = rewrite::plan_content(
            &method,
            &urlencoding::encode(member),
            clean,
            kind.as_ref(),
            None,
        );
        let attempt = Request::from_parts(parts.clone_without_body(), Body::empty());
        let mut response = forward_plan(native.clone(), attempt, plan).await;
        if response.status() == StatusCode::NOT_FOUND {
            continue;
        }
        if response.status() == StatusCode::OK {
            deploy::add_download_headers(state, member, &decode(clean), response.headers_mut())
                .await;
        }
        return response;
    }
    let resp = ArtifactoryError::not_found("Could not find resource").into_response();
    if method == Method::HEAD {
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, Body::empty());
    }
    resp
}

fn artifactory_base(headers: &HeaderMap, uri: &Uri) -> String {
    format!(
        "{}/artifactory",
        crate::api::extractors::request_base_url_from_request(headers, Some(uri))
            .trim_end_matches('/')
    )
}

/// An `/artifactory/api/...` endpoint no compat module serves yet: `401` to
/// a caller without credentials (as the management APIs answer), else `501`.
fn other_api(request: &Request, path: &str) -> Response {
    let has_credential = request.headers().contains_key(header::AUTHORIZATION)
        || request.headers().contains_key("x-api-key")
        || request.headers().contains_key("x-jfrog-art-api");
    if has_credential {
        ArtifactoryError::new(
            StatusCode::NOT_IMPLEMENTED,
            format!("Not implemented: {path}"),
        )
        .into_response()
    } else {
        unauthorized(path, AUTH_REQUIRED)
    }
}

/// The original's `404` text of `api/download/<key>/<path>` for a key that
/// names no repository.
fn download_missing(key: &str, path: &str) -> String {
    format!("Failed to find the repository '{key}' specified in the request.; Path: '{key}:{path}'")
}

fn decode(segment: &str) -> String {
    urlencoding::decode(segment)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| segment.to_string())
}

/// What a key names: from the shared repo cache when fresh, else one query.
/// Only routing depends on it; access is decided by the native middleware.
pub(crate) async fn lookup(state: &SharedState, key: &str) -> Option<RepoKind> {
    {
        let cache = state.repo_cache.read().await;
        if let Some((entry, at)) = cache.get(key) {
            if at.elapsed().as_secs() < REPO_CACHE_TTL_SECS {
                return Some(RepoKind {
                    format: entry.format.clone(),
                    repo_type: entry.repo_type.clone(),
                });
            }
        }
    }
    use arsenal_store::Row;
    let row = arsenal_store::query(
        "SELECT format::text AS format, repo_type::text AS repo_type FROM repositories \
         WHERE key = $1 AND key NOT LIKE '~deleting~%'",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()?;
    Some(RepoKind {
        format: row.get("format"),
        repo_type: row.get("repo_type"),
    })
}

/// A body-less `HEAD` of `archive` in `target`, carrying the caller's
/// credentials, and the plan that sends it to the native route: the read
/// check an archive entry needs (REQ-AF-CLEANUP-015).
fn archive_probe(
    parts: &axum::http::request::Parts,
    target: &str,
    archive: &str,
    repo: Option<&RepoKind>,
    cache_of: Option<&RepoKind>,
) -> (Request, Plan) {
    let mut probe = parts.clone_without_body();
    probe.method = Method::HEAD;
    probe.headers.remove(header::RANGE);
    let encoded = encode_path(archive);
    let plan = rewrite::plan_content(
        &Method::HEAD,
        &urlencoding::encode(target),
        &encoded,
        repo,
        cache_of,
    );
    (Request::from_parts(probe, Body::empty()), plan)
}

/// `path` with each segment percent-encoded.
fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The request with its URI replaced by `target` (plus the original query).
///
/// The extensions are rebuilt rather than carried over: the outer router's
/// path parameters live there, and the native router would append its own
/// to them, breaking every `Path<(..)>` extractor. Only what the native stack
/// reads from the outer layers is copied.
pub(crate) fn rebuild(request: Request, target: &str) -> Result<Request, Response> {
    let (parts, body) = request.into_parts();
    let uri = match parts.uri.query() {
        Some(q) => format!("{target}?{q}"),
        None => target.to_string(),
    };
    let uri: Uri = uri
        .parse()
        .map_err(|_| ArtifactoryError::bad_request("Invalid request path").into_response())?;
    let mut forwarded = Request::new(body);
    *forwarded.method_mut() = parts.method;
    *forwarded.uri_mut() = uri;
    *forwarded.version_mut() = parts.version;
    *forwarded.headers_mut() = parts.headers;
    let ext = forwarded.extensions_mut();
    if let Some(ci) = parts.extensions.get::<ConnectInfo<std::net::SocketAddr>>() {
        ext.insert(*ci);
    }
    if let Some(id) = parts.extensions.get::<CorrelationId>() {
        ext.insert(id.clone());
    }
    if let Some(o) = parts.extensions.get::<super::maven::Overwrite>() {
        ext.insert(*o);
    }
    if let Some(u) = parts.extensions.get::<super::pypi::ArtifactoryUpload>() {
        ext.insert(*u);
    }
    if let Some(p) = parts.extensions.get::<ExternalPathPrefix>() {
        ext.insert(*p);
    }
    let original = parts
        .extensions
        .get::<OriginalUri>()
        .map(|o| o.0.clone())
        .unwrap_or(parts.uri);
    ext.insert(OriginalUri(original));
    Ok(forwarded)
}

/// The Artifactory contract on a native content response.
pub(crate) async fn translate(method: &Method, response: Response) -> Response {
    let status = response.status();
    if *method == Method::DELETE && status == StatusCode::OK {
        let (mut parts, _) = response.into_parts();
        parts.status = StatusCode::NO_CONTENT;
        strip_entity_headers(&mut parts.headers);
        return Response::from_parts(parts, Body::empty());
    }
    if !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    let (parts, body) = response.into_parts();
    let message = read_capped(body)
        .await
        .and_then(|b| error_message(&b))
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("Error").to_string());
    let mut out = ArtifactoryError::new(status, message).into_response();
    if let Some(miss) = parts.extensions.get::<access::ChecksumMiss>() {
        out.extensions_mut().insert(*miss);
    }
    for (name, value) in parts.headers.iter() {
        if name == header::CONTENT_TYPE
            || name == header::CONTENT_LENGTH
            || name == header::WWW_AUTHENTICATE
        {
            continue;
        }
        out.headers_mut().append(name.clone(), value.clone());
    }
    if status == StatusCode::UNAUTHORIZED {
        out.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static(REALM_CHALLENGE),
        );
    }
    if *method == Method::HEAD {
        let (mut parts, _) = out.into_parts();
        parts.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::empty());
    }
    out
}

fn strip_entity_headers(headers: &mut HeaderMap) {
    headers.remove(header::CONTENT_TYPE);
    headers.remove(header::CONTENT_LENGTH);
}

/// The body, if it fits in [`ERROR_BODY_CAP`]. Read chunk by chunk so an
/// oversized body is abandoned without being buffered.
pub(super) async fn read_capped(body: Body) -> Option<Vec<u8>> {
    let mut stream = body.into_data_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if buf.len() + chunk.len() > ERROR_BODY_CAP {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    Some(buf)
}

/// The human-readable message of a native error body: the `message` (fork
/// `AppError`), `error` (npm style) or first `errors[].message` of a JSON
/// body, or a short plain-text body.
fn error_message(body: &[u8]) -> Option<String> {
    if let Ok(json) = serde_json::from_slice::<serde_json::Value>(body) {
        let found = json
            .get("message")
            .or_else(|| json.get("error"))
            .or_else(|| json.pointer("/errors/0/message"))
            .and_then(|v| v.as_str());
        return found.map(str::to_string);
    }
    let text = std::str::from_utf8(body).ok()?.trim();
    (!text.is_empty() && text.len() <= 1024 && !text.starts_with('<')).then(|| text.to_string())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn download_of_an_unknown_key_names_key_and_path() {
        assert_eq!(
            download_missing("a", "b.txt"),
            "Failed to find the repository 'a' specified in the request.; Path: 'a:b.txt'"
        );
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = read_capped(resp.into_body()).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn failed(status: StatusCode) -> Response {
        ArtifactoryError::new(status, "Failed to fetch from upstream").into_response()
    }

    #[tokio::test]
    async fn unreachable_upstream_is_404_unless_hard_fail() {
        let soft = soft_fail(&Method::GET, Some(false), failed(StatusCode::BAD_GATEWAY)).await;
        assert_eq!(soft.status(), StatusCode::NOT_FOUND);
        let v = body_json(soft).await;
        assert!(v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("Failed to fetch from upstream"));
        let head = soft_fail(
            &Method::HEAD,
            Some(false),
            failed(StatusCode::GATEWAY_TIMEOUT),
        )
        .await;
        assert_eq!(head.status(), StatusCode::NOT_FOUND);
        assert!(read_capped(head.into_body()).await.unwrap().is_empty());

        let hard = soft_fail(&Method::GET, Some(true), failed(StatusCode::BAD_GATEWAY)).await;
        assert_eq!(hard.status(), StatusCode::BAD_GATEWAY);
        let local = soft_fail(&Method::GET, None, failed(StatusCode::BAD_GATEWAY)).await;
        assert_eq!(local.status(), StatusCode::BAD_GATEWAY);
        let put = soft_fail(&Method::PUT, Some(false), failed(StatusCode::BAD_GATEWAY)).await;
        assert_eq!(put.status(), StatusCode::BAD_GATEWAY);
        let other = soft_fail(
            &Method::GET,
            Some(false),
            failed(StatusCode::INTERNAL_SERVER_ERROR),
        )
        .await;
        assert_eq!(other.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn error_message_reads_every_native_shape() {
        let m = |v: Value| error_message(v.to_string().as_bytes());
        assert_eq!(
            m(json!({"code":"NOT_FOUND","message":"Artifact not found"})),
            Some("Artifact not found".into())
        );
        assert_eq!(m(json!({"error":"nope"})), Some("nope".into()));
        assert_eq!(
            m(json!({"errors":[{"status":404,"message":"x"}]})),
            Some("x".into())
        );
        assert_eq!(m(json!({"other":1})), None);
        assert_eq!(
            error_message(b"Repository not found\n"),
            Some("Repository not found".into())
        );
        assert_eq!(error_message(b"<html>404</html>"), None);
        assert_eq!(error_message(b"  "), None);
    }

    #[tokio::test]
    async fn native_errors_become_the_artifactory_envelope() {
        let native = (
            StatusCode::NOT_FOUND,
            [(header::RETRY_AFTER, "1")],
            axum::Json(json!({"code":"NOT_FOUND","message":"Artifact not found"})),
        )
            .into_response();
        let resp = translate(&Method::GET, native).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(resp.headers()[header::RETRY_AFTER], "1");
        let body = body_json(resp).await;
        assert_eq!(body["errors"][0]["status"], 404);
        assert_eq!(body["errors"][0]["message"], "Artifact not found");
    }

    #[tokio::test]
    async fn unauthorized_challenges_with_the_artifactory_realm() {
        let native = Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .header(header::WWW_AUTHENTICATE, "Basic realm=\"artifact-keeper\"")
            .header(header::WWW_AUTHENTICATE, "Bearer realm=\"artifact-keeper\"")
            .body(Body::from("Unauthorized"))
            .unwrap();
        let resp = translate(&Method::PUT, native).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let challenges: Vec<_> = resp
            .headers()
            .get_all(header::WWW_AUTHENTICATE)
            .iter()
            .collect();
        assert_eq!(challenges, vec![REALM_CHALLENGE]);
        assert_eq!(body_json(resp).await["errors"][0]["status"], 401);
    }

    fn whole(body: &'static str) -> Response {
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_LENGTH, body.len())
            .body(Body::from(body))
            .unwrap()
    }

    fn range_headers(range: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::RANGE, HeaderValue::from_str(range).unwrap());
        h
    }

    #[tokio::test]
    async fn format_api_reads_honour_range() {
        let resp = ranged(
            &Method::GET,
            &range_headers("bytes=2-5"),
            whole("0123456789"),
        );
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes 2-5/10");
        assert_eq!(read_capped(resp.into_body()).await.unwrap(), b"2345");
    }

    #[tokio::test]
    async fn range_is_left_alone_without_header_or_on_writes() {
        let resp = ranged(&Method::GET, &HeaderMap::new(), whole("0123456789"));
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = ranged(&Method::PUT, &range_headers("bytes=0-1"), whole("01"));
        assert_eq!(resp.status(), StatusCode::OK);
        let not_found = (StatusCode::NOT_FOUND, "x").into_response();
        let resp = ranged(&Method::GET, &range_headers("bytes=0-1"), not_found);
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn head_errors_keep_status_and_drop_the_body() {
        let native = (StatusCode::NOT_FOUND, "Repository not found").into_response();
        let resp = translate(&Method::HEAD, native).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(read_capped(resp.into_body()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_checksum_miss_keeps_its_marker_through_translation() {
        let mut native = (StatusCode::NOT_FOUND, "no item").into_response();
        native.extensions_mut().insert(access::ChecksumMiss);
        let resp = translate(&Method::PUT, native).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(resp.extensions().get::<access::ChecksumMiss>().is_some());
        let plain = (StatusCode::NOT_FOUND, "no repo").into_response();
        let resp = translate(&Method::PUT, plain).await;
        assert!(resp.extensions().get::<access::ChecksumMiss>().is_none());
    }

    #[tokio::test]
    async fn successful_delete_is_204_and_success_passes_through() {
        let resp = translate(&Method::DELETE, (StatusCode::OK, "").into_response()).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert!(resp.headers().get(header::CONTENT_TYPE).is_none());

        let resp = translate(&Method::GET, (StatusCode::OK, "bytes").into_response()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(read_capped(resp.into_body()).await.unwrap(), b"bytes");
    }

    #[tokio::test]
    async fn oversized_error_bodies_keep_a_generic_message() {
        let big = "x".repeat(ERROR_BODY_CAP + 1);
        let resp = translate(
            &Method::GET,
            (StatusCode::INTERNAL_SERVER_ERROR, big).into_response(),
        )
        .await;
        let body = body_json(resp).await;
        assert_eq!(body["errors"][0]["message"], "Internal Server Error");
    }

    #[test]
    fn rebuild_replaces_the_uri_and_drops_outer_route_state() {
        let mut req = Request::builder()
            .method(Method::PUT)
            .uri("/artifactory/g/d/f.txt?x=1")
            .header("x-checksum-sha1", "abc")
            .body(Body::empty())
            .unwrap();
        let peer: std::net::SocketAddr = "10.0.0.1:1234".parse().unwrap();
        req.extensions_mut().insert(ConnectInfo(peer));
        req.extensions_mut().insert(42u32);
        let out = rebuild(req, "/compat-generic/g/d/f.txt").unwrap();
        assert_eq!(out.uri(), "/compat-generic/g/d/f.txt?x=1");
        assert_eq!(out.method(), Method::PUT);
        assert_eq!(out.headers()["x-checksum-sha1"], "abc");
        assert_eq!(
            out.extensions()
                .get::<ConnectInfo<std::net::SocketAddr>>()
                .map(|c| c.0),
            Some(peer)
        );
        assert!(out.extensions().get::<u32>().is_none());
        assert_eq!(
            out.extensions().get::<OriginalUri>().unwrap().0,
            "/artifactory/g/d/f.txt?x=1"
        );
    }

    #[test]
    fn format_api_unauthorized_has_one_basic_realm() {
        let native = || {
            Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .header(header::WWW_AUTHENTICATE, "Basic realm=\"artifact-keeper\"")
                .header(header::WWW_AUTHENTICATE, "Bearer realm=\"artifact-keeper\"")
                .header(header::WWW_AUTHENTICATE, "Cargo")
                .body(Body::from("Authentication required"))
                .unwrap()
        };
        let challenges = |r: &Response| {
            r.headers()
                .get_all(header::WWW_AUTHENTICATE)
                .iter()
                .map(|v| v.to_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        for format in [rewrite::FormatApi::Npm, rewrite::FormatApi::Pypi] {
            let resp = realm_challenge(format, native());
            assert_eq!(challenges(&resp), vec![REALM_CHALLENGE.to_string()]);
        }
        let docker = realm_challenge(rewrite::FormatApi::Docker, native());
        assert_eq!(challenges(&docker).len(), 3);
        let ok = realm_challenge(
            rewrite::FormatApi::Npm,
            (StatusCode::OK, "x").into_response(),
        );
        assert!(ok.headers().get(header::WWW_AUTHENTICATE).is_none());
    }

    #[test]
    fn npm_publish_conflict_becomes_forbidden() {
        let conflict = (StatusCode::CONFLICT, "exists").into_response();
        assert_eq!(
            npm_publish_refusal(conflict).status(),
            StatusCode::FORBIDDEN
        );
        let created = StatusCode::CREATED.into_response();
        assert_eq!(npm_publish_refusal(created).status(), StatusCode::CREATED);
    }

    #[tokio::test]
    async fn npm_api_base_url_carries_the_artifactory_prefix() {
        use crate::api::extractors::RequestBaseUrl;
        use axum::extract::FromRequestParts;
        let mut req = Request::builder()
            .uri("/artifactory/api/npm/n/pkg")
            .header(header::HOST, "h:8080")
            .body(Body::empty())
            .unwrap();
        let prefix = rewrite::FormatApi::Npm.external_prefix().unwrap();
        req.extensions_mut().insert(ExternalPathPrefix(prefix));
        let out = rebuild(req, "/npm/n/pkg").unwrap();
        assert_eq!(
            out.extensions().get::<ExternalPathPrefix>(),
            Some(&ExternalPathPrefix("/artifactory/api"))
        );
        let (mut parts, _) = out.into_parts();
        let base = RequestBaseUrl::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        assert_eq!(base.as_str(), "http://h:8080/artifactory/api");

        let plain = Request::builder()
            .uri("/npm/n/pkg")
            .header(header::HOST, "h:8080")
            .body(Body::empty())
            .unwrap();
        let (mut parts, _) = plain.into_parts();
        let base = RequestBaseUrl::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        assert_eq!(base.as_str(), "http://h:8080");
    }

    #[test]
    fn other_api_challenges_anonymous_callers_only() {
        let anon = Request::builder().body(Body::empty()).unwrap();
        assert_eq!(
            other_api(&anon, "/artifactory/api/x").status(),
            StatusCode::UNAUTHORIZED
        );
        let authed = Request::builder()
            .header(header::AUTHORIZATION, "Basic eDp5")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            other_api(&authed, "/artifactory/api/x").status(),
            StatusCode::NOT_IMPLEMENTED
        );
    }

    #[test]
    fn read_scope_names_what_a_read_touches_or_nothing_for_virtuals() {
        let kind = |t: &str| RepoKind {
            format: "generic".into(),
            repo_type: t.into(),
        };
        let pol = |t: &str| RepoPolicy::from_config("k", t, None);
        let local = (kind("local"), pol("local"));
        assert_eq!(
            read_scope("k", Some(&local.0), Some(&local.1), None),
            Some(vec!["k".to_string()])
        );
        let virt = (kind("virtual"), pol("virtual"));
        assert_eq!(read_scope("k", Some(&virt.0), Some(&virt.1), None), None);
        // Rules that could not be loaded: decide whatever the read.
        assert_eq!(read_scope("k", Some(&local.0), None, None), None);
        // `<remote>-cache` reads the remote too.
        let remote = kind("remote");
        assert_eq!(
            read_scope("r-cache", None, None, Some(&remote)),
            Some(vec!["r-cache".to_string(), "r".to_string()])
        );
        assert_eq!(
            read_scope("v-cache", None, None, Some(&kind("virtual"))),
            None
        );
        assert_eq!(
            read_scope("nope", None, None, None),
            Some(vec!["nope".to_string()])
        );
    }
}
