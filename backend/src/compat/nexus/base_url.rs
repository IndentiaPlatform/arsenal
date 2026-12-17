//! The public base URL Nexus documents carry (`url` of a repository,
//! `downloadUrl` of an asset, npm/nuget/cargo/helm metadata rewrites).
//!
//! Nexus derives it from its `Base URL` capability, else from the request.
//! The fork's equivalent is the same resolution the native API and the OIDC
//! flow use: `AK_EXTERNAL_URL` when the operator set it, else
//! `X-Forwarded-Proto` / `X-Forwarded-Host` (only from a peer inside
//! `RATE_LIMIT_TRUSTED_PROXY_CIDRS`, or any peer while that list is empty),
//! else the request authority / `Host`. No trailing slash.

use async_trait::async_trait;
use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::request::Parts,
};

use crate::api::SharedState;

/// `<scheme>://<host[:port]>` (or `AK_EXTERNAL_URL`), never ending in `/`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NexusBaseUrl(pub String);

impl NexusBaseUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `<base>/repository/<name>`: the `url` of a repository document.
    pub fn repository(&self, name: &str) -> String {
        repository_url(&self.0, name)
    }

    /// `<base>/repository/<name>/<path>`: an asset's `downloadUrl`.
    pub fn asset(&self, repository: &str, path: &str) -> String {
        asset_url(&self.0, repository, path)
    }
}

/// Pure core of the extractor (see the module docs).
pub(crate) fn resolve(
    headers: &axum::http::HeaderMap,
    uri: Option<&axum::http::Uri>,
    peer: Option<std::net::IpAddr>,
    trusted_proxies: &[crate::api::middleware::rate_limit::CidrRange],
) -> String {
    crate::api::handlers::sso::oidc_base_url(headers, uri, peer, trusted_proxies)
        .trim_end_matches('/')
        .to_string()
}

/// `<base>/repository/<name>`.
pub(crate) fn repository_url(base: &str, name: &str) -> String {
    format!(
        "{}{}/{}",
        base.trim_end_matches('/'),
        super::CONTENT_PREFIX,
        name
    )
}

/// `<base>/repository/<name>/<path>` (a leading `/` of `path` is dropped).
pub(crate) fn asset_url(base: &str, repository: &str, path: &str) -> String {
    format!(
        "{}/{}",
        repository_url(base, repository),
        path.trim_start_matches('/')
    )
}

#[async_trait]
impl FromRequestParts<SharedState> for NexusBaseUrl {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &SharedState,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());
        Ok(Self(resolve(
            &parts.headers,
            Some(&parts.uri),
            peer,
            &state.config.rate_limit_trusted_proxy_cidrs,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue, Uri};

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_static(v));
        }
        h
    }

    // `AK_EXTERNAL_URL` is cached process-wide; these tests assume it unset
    // (nextest runs each test in its own process, CI never sets it).
    fn external_set() -> bool {
        crate::api::extractors::trusted_external_url().is_some()
    }

    #[test]
    fn host_header_is_the_fallback() {
        if external_set() {
            return;
        }
        let h = headers(&[("host", "localhost:18181")]);
        assert_eq!(resolve(&h, None, None, &[]), "http://localhost:18181");
        assert_eq!(
            resolve(&HeaderMap::new(), None, None, &[]),
            "http://localhost"
        );
    }

    #[test]
    fn forwarded_headers_win_while_no_proxy_list_is_configured() {
        if external_set() {
            return;
        }
        let h = headers(&[
            ("host", "backend:8080"),
            ("x-forwarded-proto", "https"),
            ("x-forwarded-host", "nexus.example.com"),
        ]);
        assert_eq!(resolve(&h, None, None, &[]), "https://nexus.example.com");
    }

    #[test]
    fn forwarded_headers_from_an_untrusted_peer_are_ignored() {
        if external_set() {
            return;
        }
        let proxies =
            vec![crate::api::middleware::rate_limit::CidrRange::parse("10.0.0.0/8").unwrap()];
        let h = headers(&[
            ("host", "backend:8080"),
            ("x-forwarded-proto", "https"),
            ("x-forwarded-host", "evil.example"),
        ]);
        let outside = Some("192.0.2.7".parse().unwrap());
        assert_eq!(resolve(&h, None, outside, &proxies), "http://backend:8080");
        let inside = Some("10.1.2.3".parse().unwrap());
        assert_eq!(resolve(&h, None, inside, &proxies), "https://evil.example");
    }

    #[test]
    fn absolute_request_uri_authority_is_used() {
        if external_set() {
            return;
        }
        let uri: Uri = "http://127.0.0.1:18181/service/rest/v1/repositories"
            .parse()
            .unwrap();
        assert_eq!(
            resolve(&HeaderMap::new(), Some(&uri), None, &[]),
            "http://127.0.0.1:18181"
        );
    }

    #[test]
    fn repository_and_asset_urls() {
        let b = NexusBaseUrl("http://localhost:8081".into());
        assert_eq!(b.as_str(), "http://localhost:8081");
        assert_eq!(
            b.repository("maven-releases"),
            "http://localhost:8081/repository/maven-releases"
        );
        assert_eq!(
            b.asset("raw-h", "/a/b.txt"),
            "http://localhost:8081/repository/raw-h/a/b.txt"
        );
        assert_eq!(asset_url("http://h/", "r", "x"), "http://h/repository/r/x");
    }
}
