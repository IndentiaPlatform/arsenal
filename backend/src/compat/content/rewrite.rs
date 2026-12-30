//! Pure URL mapping of the Artifactory content space onto the fork's native
//! routes (DEEP-REST-005, REQ-OCI-011, REQ-PROXY-025).
//!
//! Nothing here touches the database or a request: [`parse`] splits the path
//! after `/artifactory/`, and [`plan`] picks the native route for it from the
//! method and the repository the key names. The dispatcher in
//! [`super`] does the lookups and the forwarding.

use axum::http::{Method, StatusCode};

/// Prefix of the internal router that serves generic deploys and deletes
/// (`PUT`/`DELETE /<key>/<path>`), which the download-only `/general` route
/// does not. Only reachable through the dispatcher, never from outside.
pub const GENERIC_WRITE_PREFIX: &str = "/compat-generic";

/// Prefix of the internal router that serves every content deploy
/// (`PUT /<key>/<path>`) through [`super::deploy`]: checksum verification,
/// checksum deploy and archive explode, then the native Maven or generic
/// upload handler. Only reachable through the dispatcher.
pub const DEPLOY_PREFIX: &str = "/compat-deploy";

/// Suffix Artifactory gives the cache of a remote repository (DEEP-REPO-015).
pub const CACHE_SUFFIX: &str = "-cache";

/// A path below `/artifactory/`, still percent-encoded as received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed<'a> {
    /// `/<key>/<path>`: repository content. `path` may be empty.
    Content { key: &'a str, path: &'a str },
    /// `/api/<format>/<key>/<rest>` for a package-client API the fork serves
    /// natively (npm, PyPI, Docker).
    FormatApi {
        format: FormatApi,
        key: &'a str,
        rest: &'a str,
    },
    /// Any other `/api/...` path: a REST endpoint not implemented yet.
    OtherApi,
    /// `/artifactory/` itself, or an empty key.
    Root,
}

/// The package-client APIs reachable under `/artifactory/api/<format>/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatApi {
    Npm,
    Pypi,
    Docker,
}

impl FormatApi {
    fn from_segment(segment: &str) -> Option<Self> {
        match segment {
            "npm" => Some(Self::Npm),
            "pypi" => Some(Self::Pypi),
            "docker" => Some(Self::Docker),
            _ => None,
        }
    }
}

impl FormatApi {
    /// The path prefix URLs a native handler builds for this API must carry
    /// to stay in the Artifactory URL space (REQ-NPM-004): npm builds
    /// `{base}/npm/<key>/...`, so `{origin}/artifactory/api` as the base
    /// yields `/artifactory/api/npm/<key>/...`.
    pub fn external_prefix(self) -> Option<&'static str> {
        match self {
            Self::Npm => Some("/artifactory/api"),
            Self::Pypi | Self::Docker => None,
        }
    }

    /// Whether a `401` from this API challenges with Artifactory's single
    /// Basic realm (REQ-NPM-010). npm and pip speak Basic; Docker keeps the
    /// native Bearer token handshake.
    pub fn basic_challenge(self) -> bool {
        matches!(self, Self::Npm | Self::Pypi)
    }
}

/// What the dispatcher knows about the repository a key names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoKind {
    /// `repository_format` as text (`maven`, `generic`, `npm`, ...).
    pub format: String,
    /// `repository_type` as text (`local`, `remote`, `virtual`, ...).
    pub repo_type: String,
}

impl RepoKind {
    fn is_maven(&self) -> bool {
        matches!(self.format.as_str(), "maven" | "gradle")
    }

    fn is_remote(&self) -> bool {
        self.repo_type == "remote"
    }
}

/// How the dispatcher answers a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Forward to this native path (query string appended by the caller).
    /// `content` is true for `/artifactory/<key>/<path>` requests, whose
    /// responses are translated to the Artifactory contract.
    Forward { path: String, content: bool },
    /// Answer right away with this status and message.
    Refuse(StatusCode, String),
}

/// Split the path after the `/artifactory` prefix (`rest` starts after the
/// slash: `/artifactory/a/b` → `a/b`).
pub fn parse(rest: &str) -> Parsed<'_> {
    if let Some(api) = rest
        .strip_prefix("api/")
        .or(if rest == "api" { Some("") } else { None })
    {
        let mut parts = api.splitn(3, '/');
        let segment = parts.next().unwrap_or_default();
        let key = parts.next().unwrap_or_default();
        let rest = parts.next().unwrap_or_default();
        return match FormatApi::from_segment(segment) {
            Some(format) if !key.is_empty() => Parsed::FormatApi { format, key, rest },
            _ => Parsed::OtherApi,
        };
    }
    let (key, path) = rest.split_once('/').unwrap_or((rest, ""));
    if key.is_empty() {
        Parsed::Root
    } else {
        Parsed::Content { key, path }
    }
}

/// The base key of a `<remote>-cache` key, if the key has that shape.
pub fn cache_base(key: &str) -> Option<&str> {
    key.strip_suffix(CACHE_SUFFIX).filter(|b| !b.is_empty())
}

/// Native path for a format API request. Docker requests must carry the
/// `v2` segment (`/api/docker/<key>/v2/...`).
pub fn plan_format_api(format: FormatApi, key: &str, rest: &str) -> Plan {
    match format {
        FormatApi::Npm => Plan::Forward {
            path: join("/npm", key, rest),
            content: false,
        },
        FormatApi::Pypi => Plan::Forward {
            path: join(
                "/pypi",
                key,
                &pypi_file_path(rest).unwrap_or_else(|| rest.to_string()),
            ),
            content: false,
        },
        FormatApi::Docker => match rest.strip_prefix("v2").map(|r| r.trim_start_matches('/')) {
            // The registry base (`/v2/`): the version check.
            Some("") => Plan::Forward {
                path: "/v2/".to_string(),
                content: false,
            },
            // The Artifactory token realm (DEEP-FMT-043): the native exchange.
            Some("token" | "token/") => Plan::Forward {
                path: "/v2/token".to_string(),
                content: false,
            },
            Some(image) => Plan::Forward {
                path: join("/v2", key, image),
                content: false,
            },
            None => Plan::Refuse(
                StatusCode::NOT_FOUND,
                format!("Docker API path must start with /api/docker/{key}/v2"),
            ),
        },
    }
}

/// Native path for `/artifactory/<key>/<path>`.
///
/// `repo` is what the key names, `cache_of` what the base of a `-cache` key
/// names (only looked up when `repo` is `None`). An unknown key is still
/// forwarded (to `/general`), so the native visibility middleware answers it
/// exactly as it answers a private or missing repository on every other
/// format route: no new existence oracle.
pub fn plan_content(
    method: &Method,
    key: &str,
    path: &str,
    repo: Option<&RepoKind>,
    cache_of: Option<&RepoKind>,
) -> Plan {
    let mut target_key = key;
    if repo.is_none() {
        if let (Some(base), Some(remote)) = (cache_base(key), cache_of) {
            if remote.is_remote() {
                if is_write(method) {
                    // REQ-PROXY-025: a remote's cache only fills from upstream.
                    return Plan::Refuse(
                        StatusCode::METHOD_NOT_ALLOWED,
                        format!("Deploy to the cache of remote repository '{base}' is not allowed"),
                    );
                }
                target_key = base;
            }
        }
    }
    let kind = repo.or(cache_of.filter(|_| target_key != key));
    let maven = kind.is_some_and(RepoKind::is_maven);
    let npm = kind.is_some_and(|k| crate::compat::npm::is_npm(&k.format));
    let path = match *method {
        Method::GET | Method::HEAD if maven => join("/maven", target_key, path),
        // REQ-NPM-020: the scoped Artifactory layout `@s/n/-/@s/n-<v>.tgz`
        // is served from the npm client path the native lookup knows.
        Method::GET | Method::HEAD if npm => join(
            "/general",
            target_key,
            &crate::compat::npm::client_path(path),
        ),
        Method::GET | Method::HEAD => join("/general", target_key, path),
        Method::PUT => join(DEPLOY_PREFIX, target_key, path),
        Method::DELETE => join(GENERIC_WRITE_PREFIX, target_key, path),
        _ => {
            return Plan::Refuse(
                StatusCode::METHOD_NOT_ALLOWED,
                format!("Method {method} is not supported on repository content"),
            )
        }
    };
    Plan::Forward {
        path,
        content: true,
    }
}

fn is_write(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// The native download route for an Artifactory PyPI file path
/// (`<name>/<version>/<file>` → `simple/<name>/<file>`). `None` for anything
/// else (`simple/...`, `pypi/...`, the upload root), which is forwarded as is.
fn pypi_file_path(rest: &str) -> Option<String> {
    let mut parts = rest.split('/');
    let (name, version, file) = (parts.next()?, parts.next()?, parts.next()?);
    let reserved = matches!(name, "simple" | "pypi");
    if parts.next().is_some() || reserved || [name, version, file].contains(&"") {
        return None;
    }
    Some(format!("simple/{name}/{file}"))
}

fn join(prefix: &str, key: &str, rest: &str) -> String {
    if rest.is_empty() {
        format!("{prefix}/{key}/")
    } else {
        format!("{prefix}/{key}/{rest}")
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn kind(format: &str, repo_type: &str) -> RepoKind {
        RepoKind {
            format: format.into(),
            repo_type: repo_type.into(),
        }
    }

    fn fwd(path: &str, content: bool) -> Plan {
        Plan::Forward {
            path: path.into(),
            content,
        }
    }

    #[test]
    fn only_npm_carries_an_external_prefix() {
        assert_eq!(FormatApi::Npm.external_prefix(), Some("/artifactory/api"));
        assert_eq!(FormatApi::Pypi.external_prefix(), None);
        assert_eq!(FormatApi::Docker.external_prefix(), None);
    }

    #[test]
    fn parse_splits_content_and_api_paths() {
        assert_eq!(
            parse("libs/a/b.jar"),
            Parsed::Content {
                key: "libs",
                path: "a/b.jar"
            }
        );
        assert_eq!(
            parse("libs"),
            Parsed::Content {
                key: "libs",
                path: ""
            }
        );
        assert_eq!(parse(""), Parsed::Root);
        assert_eq!(parse("/x"), Parsed::Root);
        assert_eq!(
            parse("api/npm/npm-local/left-pad"),
            Parsed::FormatApi {
                format: FormatApi::Npm,
                key: "npm-local",
                rest: "left-pad"
            }
        );
        assert_eq!(
            parse("api/docker/d/v2/app/manifests/1"),
            Parsed::FormatApi {
                format: FormatApi::Docker,
                key: "d",
                rest: "v2/app/manifests/1"
            }
        );
        assert_eq!(parse("api/storage/libs/a"), Parsed::OtherApi);
        assert_eq!(parse("api/npm"), Parsed::OtherApi);
        assert_eq!(parse("api"), Parsed::OtherApi);
        // A key that merely starts with "api" is content.
        assert_eq!(
            parse("apis/x"),
            Parsed::Content {
                key: "apis",
                path: "x"
            }
        );
    }

    #[test]
    fn docker_token_realm_is_the_native_exchange() {
        for key in ["null", "docker-local"] {
            assert_eq!(
                plan_format_api(FormatApi::Docker, key, "v2/token"),
                fwd("/v2/token", false)
            );
        }
    }

    #[test]
    fn format_apis_map_onto_native_prefixes() {
        assert_eq!(
            plan_format_api(FormatApi::Npm, "n", "@s/p/-/p-1.0.0.tgz"),
            fwd("/npm/n/@s/p/-/p-1.0.0.tgz", false)
        );
        assert_eq!(
            plan_format_api(FormatApi::Pypi, "p", "simple/requests/"),
            fwd("/pypi/p/simple/requests/", false)
        );
        assert_eq!(
            plan_format_api(FormatApi::Pypi, "p", "requests/2.0/requests-2.0.tar.gz"),
            fwd("/pypi/p/simple/requests/requests-2.0.tar.gz", false)
        );
        assert_eq!(
            plan_format_api(FormatApi::Pypi, "p", "pypi/requests/json"),
            fwd("/pypi/p/pypi/requests/json", false)
        );
        assert_eq!(
            plan_format_api(FormatApi::Pypi, "p", "simple/requests/x.whl"),
            fwd("/pypi/p/simple/requests/x.whl", false)
        );
        assert_eq!(
            plan_format_api(FormatApi::Pypi, "p", "a/b/"),
            fwd("/pypi/p/a/b/", false)
        );
        assert_eq!(
            plan_format_api(FormatApi::Docker, "d", "v2/app/tags/list"),
            fwd("/v2/d/app/tags/list", false)
        );
        assert_eq!(
            plan_format_api(FormatApi::Docker, "d", "v2/"),
            fwd("/v2/", false)
        );
        assert_eq!(
            plan_format_api(FormatApi::Docker, "d", "v2"),
            fwd("/v2/", false)
        );
        assert!(matches!(
            plan_format_api(FormatApi::Docker, "d", "app/tags/list"),
            Plan::Refuse(StatusCode::NOT_FOUND, _)
        ));
    }

    #[test]
    fn content_goes_to_maven_or_generic_by_format() {
        let maven = kind("maven", "local");
        let generic = kind("generic", "local");
        assert_eq!(
            plan_content(&Method::GET, "m", "g/a/1/a-1.jar", Some(&maven), None),
            fwd("/maven/m/g/a/1/a-1.jar", true)
        );
        assert_eq!(
            plan_content(&Method::PUT, "m", "g/a/1/a-1.jar", Some(&maven), None),
            fwd("/compat-deploy/m/g/a/1/a-1.jar", true)
        );
        // Maven has no native delete; the generic artifact delete serves it.
        assert_eq!(
            plan_content(&Method::DELETE, "m", "g/a/1/a-1.jar", Some(&maven), None),
            fwd("/compat-generic/m/g/a/1/a-1.jar", true)
        );
        assert_eq!(
            plan_content(&Method::HEAD, "g", "f.txt", Some(&generic), None),
            fwd("/general/g/f.txt", true)
        );
        assert_eq!(
            plan_content(&Method::PUT, "g", "d/f.txt", Some(&generic), None),
            fwd("/compat-deploy/g/d/f.txt", true)
        );
        assert_eq!(
            plan_content(&Method::DELETE, "g", "d", Some(&generic), None),
            fwd("/compat-generic/g/d", true)
        );
        assert!(matches!(
            plan_content(&Method::PATCH, "g", "d", Some(&generic), None),
            Plan::Refuse(StatusCode::METHOD_NOT_ALLOWED, _)
        ));
    }

    #[test]
    fn unknown_keys_still_reach_the_native_visibility_check() {
        assert_eq!(
            plan_content(&Method::GET, "nope", "x", None, None),
            fwd("/general/nope/x", true)
        );
        assert_eq!(
            plan_content(&Method::PUT, "nope", "x", None, None),
            fwd("/compat-deploy/nope/x", true)
        );
    }

    #[test]
    fn npm_reads_of_the_scoped_layout_use_the_client_path() {
        let npm = kind("npm", "local");
        let af = "@s/p/-/@s/p-1.0.0.tgz";
        assert_eq!(
            plan_content(&Method::GET, "n", af, Some(&npm), None),
            fwd("/general/n/@s/p/-/p-1.0.0.tgz", true)
        );
        assert_eq!(
            plan_content(&Method::HEAD, "n", "p/-/p-1.0.0.tgz", Some(&npm), None),
            fwd("/general/n/p/-/p-1.0.0.tgz", true)
        );
        // Deploys and other formats keep the path as written.
        assert_eq!(
            plan_content(&Method::PUT, "n", af, Some(&npm), None),
            fwd(&format!("/compat-deploy/n/{af}"), true)
        );
        assert_eq!(
            plan_content(&Method::GET, "g", af, Some(&kind("generic", "local")), None),
            fwd(&format!("/general/g/{af}"), true)
        );
    }

    #[test]
    fn remote_cache_reads_go_to_the_remote_and_deploys_are_refused() {
        let remote = kind("generic", "remote");
        assert_eq!(cache_base("r-cache"), Some("r"));
        assert_eq!(cache_base("-cache"), None);
        assert_eq!(
            plan_content(&Method::GET, "r-cache", "d/f", None, Some(&remote)),
            fwd("/general/r/d/f", true)
        );
        assert!(matches!(
            plan_content(&Method::PUT, "r-cache", "d/f", None, Some(&remote)),
            Plan::Refuse(StatusCode::METHOD_NOT_ALLOWED, _)
        ));
        let maven_remote = kind("maven", "remote");
        assert_eq!(
            plan_content(
                &Method::GET,
                "mr-cache",
                "g/a.pom",
                None,
                Some(&maven_remote)
            ),
            fwd("/maven/mr/g/a.pom", true)
        );
        // `-cache` of a local repository is just an unknown key.
        let local = kind("generic", "local");
        assert_eq!(
            plan_content(&Method::PUT, "l-cache", "x", None, Some(&local)),
            fwd("/compat-deploy/l-cache/x", true)
        );
        // A real repository whose key ends in -cache wins over the suffix.
        assert_eq!(
            plan_content(&Method::PUT, "x-cache", "f", Some(&local), Some(&remote)),
            fwd("/compat-deploy/x-cache/f", true)
        );
    }
}
