//! Client-API mapping: `/artifactory/api/<format>/<key>/...` onto the
//! fork's native format handlers (plan F0.5).
//!
//! The URL is rewritten by the pure [`native_path`] and the request is
//! handed to an internal copy of the native format routes, which carry
//! their own visibility, quota and body-limit layers. Authentication,
//! permissions and storage are therefore the native ones. Error responses
//! come back in the Artifactory envelope; successful ones pass through.
//!
//! `npm`, `pypi` and `docker` are not registered here: the MVP's
//! `content::rewrite::FormatApi` owns them.

use axum::{
    extract::{Request, State},
    http::{header, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Extension, Router,
};
use tower::ServiceExt;

use crate::api::handlers::proxy_helpers;
use crate::api::SharedState;
use crate::compat::content::{self, Native};
use crate::compat::error::ArtifactoryError;

use super::{lifecycle, reindex, selfupstream, urls};

/// Where an Artifactory format segment is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A native route prefix (`/cargo`, `/debian`, ...).
    Native(&'static str),
}

/// `/artifactory/api/<segment>/...` → its target. Segments with no native
/// handler at all are in [`COMPAT_SEGMENTS`].
pub const SEGMENTS: &[(&str, Target)] = &[
    ("go", Target::Native("/go")),
    ("cargo", Target::Native("/cargo")),
    ("nuget", Target::Native("/nuget")),
    ("gems", Target::Native("/gems")),
    ("composer", Target::Native("/composer")),
    ("pub", Target::Native("/pub")),
    ("hex", Target::Native("/hex")),
    ("swift", Target::Native("/swift")),
    ("pods", Target::Native("/cocoapods")),
    ("conan", Target::Native("/conan")),
    ("cran", Target::Native("/cran")),
    ("bazelmodules", Target::Native("/bazel")),
    ("helm", Target::Native("/helm")),
    ("terraform", Target::Native("/terraform")),
    ("huggingfaceml", Target::Native("/huggingface")),
    ("ansible", Target::Native("/ansible")),
    ("chef", Target::Native("/chef")),
    ("puppet", Target::Native("/puppet")),
    ("lfs", Target::Native("/lfs")),
    ("agentplugins", Target::Native("/agentplugins")),
    ("conda", Target::Native("/conda")),
    ("alpine", Target::Native("/alpine")),
    ("yum", Target::Native("/rpm")),
    ("deb", Target::Native("/debian")),
];

/// Segments answered entirely by a compat module (the fork has no native
/// handler): routed like [`SEGMENTS`], with no native fallback.
pub const COMPAT_SEGMENTS: &[&str] = &[
    "luarocks",
    "nix",
    "vagrant",
    "bower",
    "vcs",
    "skills",
    "agentpackages",
    "machinelearning",
];

/// The target of a segment.
pub fn target(segment: &str) -> Option<Target> {
    SEGMENTS
        .iter()
        .find(|(s, _)| *s == segment)
        .map(|(_, t)| *t)
}

/// The native path for `/artifactory/api/<segment>/<key>/<rest>` (still
/// percent-encoded). `None` when the segment is not mapped.
pub fn native_path(segment: &str, method: &Method, key: &str, rest: &str) -> Option<String> {
    let Target::Native(prefix) = target(segment)?;
    let rest = native_rest(segment, method, rest);
    Some(if rest.is_empty() {
        format!("{prefix}/{key}")
    } else {
        format!("{prefix}/{key}/{rest}")
    })
}

/// The part after the key, in the native handler's URL space.
fn native_rest(segment: &str, method: &Method, rest: &str) -> String {
    match segment {
        // Sparse index under `index/`, the download API under `v1/crates`
        // (the `dl` URL of `config.json`); `api/v1/...` is already native.
        "cargo" => {
            if let Some(r) = rest.strip_prefix("index/") {
                r.to_string()
            } else if rest.starts_with("v1/") {
                format!("api/{rest}")
            } else {
                rest.to_string()
            }
        }
        "nuget" => nuget_rest(method, rest),
        "conan" => super::lang::conan::native_rest(rest).unwrap_or_else(|| rest.to_string()),
        // A chart at the repository root (`<name>-<version>.tgz`, the URL
        // the index lists) lives under the native `charts/`.
        "helm" if !rest.contains('/') && rest.ends_with(".tgz") => format!("charts/{rest}"),
        // The published-content index is the `api/v3/collections` API.
        "ansible" if super::cloud::ansible::published_rest(method, rest).is_some() => {
            super::cloud::ansible::published_rest(method, rest).unwrap_or_default()
        }
        // Galaxy routes all end in `/`; the original also answers the bare
        // spelling of a collection, version list or version.
        "ansible"
            if matches!(*method, Method::GET | Method::HEAD)
                && rest.starts_with("api/v3/collections/")
                && !rest.ends_with('/') =>
        {
            format!("{rest}/")
        }
        _ => rest.to_string(),
    }
}

/// NuGet: the V2 feed sits at the repository root in Artifactory and under
/// `v2/` natively; a push is a `PUT` on the root.
fn nuget_rest(method: &Method, rest: &str) -> String {
    let trimmed = rest.trim_matches('/');
    if trimmed.is_empty() && *method == Method::PUT {
        return "api/v2/package".to_string();
    }
    if rest.starts_with("api/v2/package") || rest.starts_with("v3/") || rest.starts_with("v2/") {
        return rest.to_string();
    }
    // `Download/<Id>/<Version>` is the content `src` of a feed entry.
    if let Some(r) = rest.strip_prefix("Download/") {
        return format!("v2/package/{r}");
    }
    format!("v2/{rest}")
}

/// The native format router the client APIs are forwarded to.
#[derive(Clone)]
struct FormatNative(Router);

/// The reindex router (behind the compat auth layer), see [`super::reindex`].
#[derive(Clone)]
struct Reindexer(Router);

/// Routes for every mapped segment, plus `nuget/v3`.
pub fn routes(state: &SharedState, native: &Native) -> Router<SharedState> {
    let inner = FormatNative(
        native
            .format_routes
            .clone()
            .fallback(|| async { ArtifactoryError::not_found("Not Found").into_response() })
            .with_state(state.clone()),
    );
    let mut router = Router::new();
    let segments = SEGMENTS
        .iter()
        .map(|(s, _)| *s)
        .chain(COMPAT_SEGMENTS.iter().copied());
    for segment in segments {
        router = router
            .route(&format!("/artifactory/api/{segment}/{{key}}"), any(serve))
            .route(
                &format!("/artifactory/api/{segment}/{{key}}/{{*rest}}"),
                any(serve),
            );
    }
    for path in reindex::EXTRA_ROUTES.iter().chain(lifecycle::EXTRA_ROUTES) {
        router = router.route(path, any(serve));
    }
    router
        // `dotnet nuget push` PUTs to the `PackagePublish` URL plus `/`.
        .route("/artifactory/api/nuget/{key}/", any(serve))
        // The cloud product serves Git LFS only under `api/lfs/`: every
        // `api/gitlfs/` route is unknown there (REQ-AF-FORMATS-CLOUD-047).
        .route("/artifactory/api/gitlfs/{key}", any(not_found))
        .route("/artifactory/api/gitlfs/{key}/{*rest}", any(not_found))
        .route("/artifactory/api/nuget/v3/{key}", any(serve_nuget_v3))
        .route(
            "/artifactory/api/nuget/v3/{key}/{*rest}",
            any(serve_nuget_v3),
        )
        .layer(Extension(inner))
        .layer(Extension(Reindexer(reindex::router(state))))
}

async fn not_found() -> Response {
    ArtifactoryError::not_found("Not Found").into_response()
}

/// `(segment, key, rest)` of a request path below `/artifactory/api/`.
pub(crate) fn split(path: &str) -> Option<(&str, &str, &str)> {
    let api = path.strip_prefix("/artifactory/api/")?;
    let (segment, after) = api.split_once('/')?;
    let (key, rest) = after.split_once('/').unwrap_or((after, ""));
    (!key.is_empty()).then_some((segment, key, rest))
}

/// The compat content dispatcher, which serves wave core's
/// `api/{pods,nuget,pub,terraform}/...` extensions (`compat::formats_ext`).
/// These routes shadow the dispatcher's `/artifactory/*rest` for the same
/// segments, so the requests core claims are handed back to it.
#[derive(Clone)]
pub struct CoreApi(pub Router);

/// Requests wave core serves ahead of this module (its classifiers are
/// narrow): the CocoaPods index files (REQ-AF-STORAGE-033/042), a NuGet push
/// that may need version normalization (REQ-AF-BUILDS-029), and the whole
/// Terraform state backend `api/terraform/remote/...` (REQ-AF-STORAGE-027,
/// REQ-ACCESS-107; core's `formats_ext::terraform` is its one owner).
/// Core's Pub package documents in SemVer order (REQ-AF-BUILDS-028) are
/// asked from the `pub` branch of [`serve`], which keeps the remote forward.
pub fn core_first(method: &Method, segment: &str, key: &str, rest: &str) -> bool {
    use crate::compat::formats_ext as ext;
    let tail = format!("{key}/{rest}");
    match segment {
        // `all_pods.txt` of a hosted repository is the CDN index the
        // formats wave generates (REQ-AF-FORMATS-LANG-029); core answers it
        // for the rest (a virtual's empty list) from the `pods` branch.
        "pods" => ext::pods::classify(method, &tail)
            .is_some_and(|(_, extra)| extra != ext::pods::Extra::AllPods),
        "nuget" => ext::nuget_push::push_key(method, &tail).is_some(),
        "terraform" => key == "remote",
        _ => false,
    }
}

/// Requests this module leaves unserved that wave core's Terraform API
/// knows (the repository-scoped module listing and search,
/// REQ-AF-STORAGE-028, REQ-AF-SEARCH-036).
pub fn core_fallback(method: &Method, segment: &str, key: &str, rest: &str) -> bool {
    segment == "terraform"
        && crate::compat::formats_ext::terraform::parse(method, &format!("{key}/{rest}")).is_some()
}

async fn to_core(core: Router, request: Request, path: &str) -> Response {
    match content::rebuild(request, path) {
        Ok(request) => match core.oneshot(request).await {
            Ok(r) => r,
            Err(never) => match never {},
        },
        Err(refusal) => refusal,
    }
}

async fn serve(
    State(state): State<SharedState>,
    Extension(FormatNative(native)): Extension<FormatNative>,
    Extension(Reindexer(reindexer)): Extension<Reindexer>,
    core: Option<Extension<CoreApi>>,
    request: Request,
) -> Response {
    // A plain `OPTIONS` of a registered content-space write route (the
    // reindex routes, `api/pods/<key>/reindex` included) answers as in the
    // content dispatcher these routes shadow (REQ-ACCESS-102).
    if let Some(response) = crate::compat::platform::ui::writes::content_options(&request) {
        return response;
    }
    let path = request.uri().path().to_string();
    let core = core.map(|Extension(CoreApi(r))| r);
    if let (Some(core), Some((segment, key, rest))) = (&core, split(&path)) {
        if core_first(request.method(), segment, key, rest) {
            return to_core(core.clone(), request, &path).await;
        }
    }
    let request = match split(&path) {
        Some(("go", key, rest)) => {
            match super::lang::go::serve(&state, &native, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("cargo", key, rest)) => {
            match super::lang::cargo::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("gems", key, rest)) => {
            match super::lang::gems::serve(&state, &native, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("composer", key, rest)) => {
            match super::lang::composer::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("pub", key, rest)) => {
            match super::lang::r#pub::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                // The package documents of stored archives in SemVer order
                // (core, REQ-AF-BUILDS-028); a remote, or a package nothing
                // stores, goes on to the native forward below, whose
                // document URLs are rewritten to the pub API (LANG-025).
                Err(request) => {
                    let auth = crate::compat::auth::CompatAuthState::new(&state);
                    match crate::compat::formats_ext::pub_semver::answer(
                        &state, &auth, *request, key, rest,
                    )
                    .await
                    {
                        Ok(resp) => return resp,
                        Err(request) => *request,
                    }
                }
            }
        }
        Some(("swift", key, rest)) => {
            match super::lang::swift::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("pods", key, rest)) => {
            match super::lang::pods::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => match &core {
                    Some(core)
                        if crate::compat::formats_ext::pods::classify(
                            request.method(),
                            &format!("{key}/{rest}"),
                        )
                        .is_some() =>
                    {
                        return to_core(core.clone(), *request, &path).await;
                    }
                    _ => *request,
                },
            }
        }
        Some(("hex", key, rest)) => {
            match super::lang::hex::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("cran", key, rest)) => {
            match super::lang::cran::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("luarocks", key, rest)) => {
            match super::lang::luarocks::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("nix", key, rest)) => match super::os::nix::serve(&state, key, rest, request).await {
            Ok(resp) => return resp,
            Err(request) => *request,
        },
        Some(("vagrant", key, rest)) => {
            match super::os::vagrant::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("bazelmodules", key, rest)) => {
            match super::lang::bazel::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("conda", key, rest)) => {
            match super::os::conda::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("deb", key, rest)) => {
            match super::os::debian::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("helm", key, rest)) => {
            match super::cloud::helm::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("terraform", key, rest)) => {
            match super::cloud::terraform::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => match &core {
                    Some(core) if core_fallback(request.method(), "terraform", key, rest) => {
                        return to_core(core.clone(), *request, &path).await;
                    }
                    _ => *request,
                },
            }
        }
        Some(("huggingfaceml", key, rest)) => {
            match super::cloud::huggingface::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("ansible", key, rest)) => {
            match super::cloud::ansible::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("chef", key, rest)) => {
            match super::cloud::chef::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("bower", key, rest)) => {
            match super::cloud::bower::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        // `api/vcs/<op>/<key>/...`: the "key" segment is the operation.
        Some(("vcs", op, rest)) => {
            match super::cloud::vcs::serve(&state, op, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("lfs", key, rest)) => {
            match super::cloud::lfs::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("puppet", key, rest)) => {
            match super::cloud::puppet::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("skills", key, rest)) => {
            match super::cloud::skills::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("machinelearning", key, rest)) => {
            match super::cloud::machinelearning::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("agentpackages", key, rest)) => {
            match super::cloud::agentpackages::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("agentplugins", key, rest)) => {
            match super::cloud::agentplugins::serve(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("conan", key, rest)) => {
            match super::lang::conan::serve(&state, &native, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        Some(("nuget", key, rest)) => {
            match super::lang::nuget::serve_v2(&state, key, rest, request).await {
                Ok(resp) => return resp,
                Err(request) => *request,
            }
        }
        _ => request,
    };
    if request.method() == Method::POST && reindex::of_path(&path).is_some() {
        return match reindexer.oneshot(request).await {
            Ok(r) => r,
            Err(never) => match never {},
        };
    }
    if let Some(stored) = descriptor_path(request.method(), &path) {
        return serve_stored(request, &stored).await;
    }
    let target = split(&path)
        .and_then(|(segment, key, rest)| native_path(segment, request.method(), key, rest));
    let (method, query) = (
        request.method().clone(),
        request.uri().query().map(str::to_string),
    );
    let af = urls::Bases::of_request(request.headers(), request.uri()).af;
    match target {
        Some(t) => {
            let resp = forward(native, request, &t).await;
            match split(&path) {
                Some(("nuget", _, rest)) => {
                    super::lang::nuget::filter_feed(&method, rest, query.as_deref(), resp).await
                }
                Some(("conan", key, rest)) => {
                    super::lang::conan::after_forward(&state, key, &method, rest, resp).await
                }
                Some(("composer", key, rest)) => {
                    super::lang::composer::after_forward(&state, key, &method, rest, &af, resp)
                        .await
                }
                Some(("helm", key, rest)) => {
                    super::cloud::helm::after_forward(&state, key, &method, rest, &af, resp).await
                }
                Some(("lfs", _, rest)) => {
                    super::cloud::lfs::after_forward(&method, rest, query.as_deref(), resp).await
                }
                Some(("agentplugins", key, rest)) => {
                    super::cloud::agentplugins::after_forward(&state, key, &method, rest, &af, resp)
                        .await
                }
                Some(("bazelmodules", key, rest)) => {
                    let base = format!("{af}/api/bazelmodules/{key}");
                    super::lang::bazel::after_forward(&method, rest, &base, resp).await
                }
                _ => resp,
            }
        }
        None => ArtifactoryError::not_found("Not Found").into_response(),
    }
}

/// `/artifactory/api/nuget/v3/<key>/<rest>` → `/nuget/<key>/v3/<rest>`; a
/// `PUT` on the V3 root is a push, as on the V2 one.
async fn serve_nuget_v3(
    State(state): State<SharedState>,
    Extension(FormatNative(native)): Extension<FormatNative>,
    request: Request,
) -> Response {
    let path = request.uri().path().to_string();
    let Some((key, rest)) = path
        .strip_prefix("/artifactory/api/nuget/v3/")
        .map(|r| r.split_once('/').unwrap_or((r, "")))
        .filter(|(key, _)| !key.is_empty())
    else {
        return ArtifactoryError::not_found("Not Found").into_response();
    };
    let request = match super::lang::nuget::serve_v3(&state, key, rest, request).await {
        Ok(resp) => return resp,
        Err(request) => *request,
    };
    match nuget_v3_path(request.method(), key, rest) {
        Some(t) => forward(native, request, &t).await,
        None => ArtifactoryError::not_found("Not Found").into_response(),
    }
}

/// `/artifactory/<key>/<stored>` for a read of a static descriptor
/// (`CocoaPods-version.yml`, `bazel_registry.json`, `nix-cache-info`).
fn descriptor_path(method: &Method, path: &str) -> Option<String> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let (segment, key, rest) = split(path)?;
    let stored = lifecycle::stored_path(segment, rest)?;
    Some(format!("/artifactory/{key}/{stored}"))
}

/// Serve a stored file through the content path: the repository's own
/// permissions apply, and remotes and virtuals resolve it like any item.
async fn serve_stored(request: Request, target: &str) -> Response {
    let forwarded = match content::rebuild(request, target) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    selfupstream::oneshot(forwarded)
        .await
        .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response())
}

/// The native target of a V3 request; `None` for the flat container,
/// which Artifactory does not serve (`PackageBaseAddress` is not
/// advertised; registration leaves download through `Download/`).
fn nuget_v3_path(method: &Method, key: &str, rest: &str) -> Option<String> {
    if rest.trim_matches('/').is_empty() && *method == Method::PUT {
        return Some(format!("/nuget/{key}/api/v2/package"));
    }
    if rest == "flatcontainer" || rest.starts_with("flatcontainer/") {
        return None;
    }
    if rest == "query" {
        return Some(format!("/nuget/{key}/v3/search"));
    }
    Some(format!("/nuget/{key}/v3/{rest}"))
}

/// Forward to the native router; errors get the Artifactory envelope,
/// successful reads honour a `Range` the native route ignored.
async fn forward(native: Router, request: Request, target: &str) -> Response {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let forwarded = match content::rebuild(request, target) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let bases = urls::Bases::of_request(forwarded.headers(), forwarded.uri());
    let response = match native.oneshot(forwarded).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    let status = response.status();
    if status.is_client_error() || status.is_server_error() {
        return content::translate(&method, response).await;
    }
    if status == StatusCode::OK
        && matches!(method, Method::GET | Method::HEAD)
        && headers.contains_key(header::RANGE)
    {
        let response = urls::rewrite_response(response, &bases, method == Method::HEAD).await;
        return proxy_helpers::apply_range_to_streamed_serve(
            response,
            &headers,
            method == Method::HEAD,
        )
        .unwrap_or_else(|refused| refused);
    }
    urls::rewrite_response(response, &bases, method == Method::HEAD).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn options_on_a_format_reindex_route_answers_allow_post() {
        use tower::ServiceExt;
        let state = crate::compat::tests::test_state();
        let app = routes(&state, &crate::compat::tests::test_native()).with_state(state);
        let res = app
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/artifactory/api/pods/epdeepzz/reindex")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[axum::http::header::ALLOW], "POST");
    }
    use axum::body::Body;

    fn path(segment: &str, method: Method, rest: &str) -> Option<String> {
        native_path(segment, &method, "k", rest)
    }

    #[test]
    fn plain_segments_map_onto_the_native_prefix() {
        assert_eq!(
            path("go", Method::GET, "golang.org/x/text/@v/list").as_deref(),
            Some("/go/k/golang.org/x/text/@v/list")
        );
        assert_eq!(
            path("pods", Method::GET, "all_pods").as_deref(),
            Some("/cocoapods/k/all_pods")
        );
        assert_eq!(
            path("bazelmodules", Method::GET, "bazel_registry.json").as_deref(),
            Some("/bazel/k/bazel_registry.json")
        );
        assert_eq!(
            path("huggingfaceml", Method::GET, "api/models/a/b").as_deref(),
            Some("/huggingface/k/api/models/a/b")
        );
        assert_eq!(path("deb", Method::GET, "").as_deref(), Some("/debian/k"));
        assert_eq!(
            path("yum", Method::GET, "repodata/repomd.xml").as_deref(),
            Some("/rpm/k/repodata/repomd.xml")
        );
    }

    #[test]
    fn descriptor_reads_go_to_storage() {
        assert_eq!(
            descriptor_path(
                &Method::GET,
                "/artifactory/api/pods/k/CocoaPods-version.yml"
            )
            .as_deref(),
            Some("/artifactory/k/.pod/cdn/CocoaPods-version.yml")
        );
        assert_eq!(
            descriptor_path(&Method::HEAD, "/artifactory/api/nix/k/nix-cache-info").as_deref(),
            Some("/artifactory/k/nix-cache-info")
        );
        assert_eq!(
            descriptor_path(&Method::PUT, "/artifactory/api/nix/k/nix-cache-info"),
            None
        );
        assert_eq!(
            descriptor_path(&Method::GET, "/artifactory/api/pods/k/all_pods.txt"),
            None
        );
    }

    #[tokio::test]
    async fn a_descriptor_read_without_a_served_router_is_not_found() {
        let req = Request::builder()
            .uri("/artifactory/api/nix/k/nix-cache-info")
            .body(Body::empty())
            .unwrap();
        let resp = serve_stored(req, "/artifactory/k/nix-cache-info").await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn unmapped_segments_and_mvp_segments_are_not_claimed() {
        for s in COMPAT_SEGMENTS {
            assert_eq!(target(s), None, "{s} is answered by a compat module only");
        }
        for s in ["npm", "pypi", "docker", "luarocks", "nix", "repositories"] {
            assert_eq!(path(s, Method::GET, "x"), None, "{s}");
        }
    }

    #[test]
    fn cargo_index_and_download_paths() {
        assert_eq!(
            path("cargo", Method::GET, "index/config.json").as_deref(),
            Some("/cargo/k/config.json")
        );
        assert_eq!(
            path("cargo", Method::GET, "index/it/oa/itoa").as_deref(),
            Some("/cargo/k/it/oa/itoa")
        );
        assert_eq!(
            path("cargo", Method::GET, "v1/crates/itoa/1.0.0/download").as_deref(),
            Some("/cargo/k/api/v1/crates/itoa/1.0.0/download")
        );
        assert_eq!(
            path("cargo", Method::GET, "api/v1/crates").as_deref(),
            Some("/cargo/k/api/v1/crates")
        );
    }

    #[test]
    fn nuget_v2_feed_push_and_v3() {
        assert_eq!(
            path("nuget", Method::PUT, "").as_deref(),
            Some("/nuget/k/api/v2/package")
        );
        assert_eq!(
            path("nuget", Method::PUT, "/").as_deref(),
            Some("/nuget/k/api/v2/package")
        );
        assert_eq!(
            path("nuget", Method::GET, "FindPackagesById()").as_deref(),
            Some("/nuget/k/v2/FindPackagesById()")
        );
        assert_eq!(
            path("nuget", Method::GET, "").as_deref(),
            Some("/nuget/k/v2/")
        );
        assert_eq!(
            path("nuget", Method::GET, "v3/index.json").as_deref(),
            Some("/nuget/k/v3/index.json")
        );
        assert_eq!(
            path("nuget", Method::GET, "Download/Ep.A/1.0.0").as_deref(),
            Some("/nuget/k/v2/package/Ep.A/1.0.0")
        );
        assert_eq!(
            nuget_v3_path(&Method::GET, "k", "index.json").as_deref(),
            Some("/nuget/k/v3/index.json")
        );
        assert_eq!(
            nuget_v3_path(&Method::PUT, "k", "").as_deref(),
            Some("/nuget/k/api/v2/package")
        );
        assert_eq!(
            nuget_v3_path(&Method::GET, "k", "query").as_deref(),
            Some("/nuget/k/v3/search")
        );
        assert_eq!(
            nuget_v3_path(&Method::GET, "k", "flatcontainer/a/index.json"),
            None
        );
        assert_eq!(nuget_v3_path(&Method::GET, "k", "flatcontainer"), None);
    }

    #[test]
    fn ansible_collection_paths_get_their_trailing_slash() {
        assert_eq!(
            path("ansible", Method::GET, "api/v3/collections/a/b").as_deref(),
            Some("/ansible/k/api/v3/collections/a/b/")
        );
        assert_eq!(
            path("ansible", Method::GET, "api/v3/collections/a/b/").as_deref(),
            Some("/ansible/k/api/v3/collections/a/b/")
        );
        assert_eq!(
            path("ansible", Method::POST, "api/v3/artifacts/collections").as_deref(),
            Some("/ansible/k/api/v3/artifacts/collections")
        );
    }

    #[test]
    fn helm_root_charts_live_under_charts() {
        assert_eq!(
            path("helm", Method::GET, "c-1.0.0.tgz").as_deref(),
            Some("/helm/k/charts/c-1.0.0.tgz")
        );
        assert_eq!(
            path("helm", Method::GET, "index.yaml").as_deref(),
            Some("/helm/k/index.yaml")
        );
        assert_eq!(
            path("helm", Method::GET, "sub/c-1.0.0.tgz").as_deref(),
            Some("/helm/k/sub/c-1.0.0.tgz")
        );
    }

    #[test]
    fn split_reads_segment_key_and_rest() {
        assert_eq!(split("/artifactory/api/go/k/a/b"), Some(("go", "k", "a/b")));
        assert_eq!(split("/artifactory/api/go/k"), Some(("go", "k", "")));
        assert_eq!(split("/artifactory/api/go/k/"), Some(("go", "k", "")));
        assert_eq!(split("/artifactory/api/go/"), None);
        assert_eq!(split("/other"), None);
    }

    #[allow(clippy::disallowed_methods)] // test-only, bounded
    async fn body_bytes(resp: Response) -> Vec<u8> {
        axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap()
            .to_vec()
    }

    async fn call(uri: &str, method: Method) -> Response {
        let state = crate::compat::tests::test_state();
        let native = Native {
            format_routes: Router::new()
                .route(
                    "/cargo/{k}/config.json",
                    any(|req: Request| async move {
                        (StatusCode::OK, req.uri().to_string()).into_response()
                    }),
                )
                .route(
                    "/cargo/{k}/api/v1/me",
                    any(|base: crate::api::extractors::RequestBaseUrl| async move {
                        axum::Json(serde_json::json!({
                            "dl": format!("{}/cargo/k/api/v1/crates", base.as_str()),
                        }))
                        .into_response()
                    }),
                ),
            ..crate::compat::tests::test_native()
        };
        let app: Router = routes(&state, &native).with_state(state);
        app.oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("host", "h:1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn requests_reach_the_native_route_with_the_query() {
        let resp = call(
            "/artifactory/api/cargo/k/index/config.json?x=1",
            Method::GET,
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_bytes(resp).await;
        assert_eq!(&body[..], b"/cargo/k/config.json?x=1");
    }

    #[tokio::test]
    async fn native_urls_come_back_in_the_artifactory_space() {
        let resp = call("/artifactory/api/cargo/k/v1/me", Method::GET).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_slice(&body_bytes(resp).await).unwrap();
        assert_eq!(json["dl"], "http://h:1/artifactory/api/cargo/k/v1/crates");
    }

    #[tokio::test]
    async fn native_misses_answer_in_the_artifactory_envelope() {
        let resp = call("/artifactory/api/go/k/x/@v/list", Method::GET).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_bytes(resp).await;
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["errors"][0]["status"], 404);
    }

    #[tokio::test]
    async fn nuget_push_url_with_a_trailing_slash_is_routed() {
        // No such repository: the client API answers, not the fallback.
        let resp = call("/artifactory/api/nuget/k/", Method::GET).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        #[allow(clippy::disallowed_methods)] // a small test body
        let body = axum::body::to_bytes(resp.into_body(), 1 << 16)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["errors"][0]["status"], 404);
    }

    #[tokio::test]
    async fn nuget_v3_routes_win_over_the_key_parameter() {
        let resp = call("/artifactory/api/nuget/v3/k/index.json", Method::GET).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
}
