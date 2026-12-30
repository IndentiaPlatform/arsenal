//! Cargo content under `/repository/<r>/` (REQ-NEXUS-CONTENT-081).
//!
//! `config.json` and the hosted/group index are answered by
//! [`super::cargo_hosted`]. Its `dl` is `<b>/crates`, and cargo appends
//! `/{crate}/{version}/download` to a `dl` without markers, so
//! `crates/<n>/<v>/download` is mapped onto the native download route; the
//! sparse index files (`1/<n>`, `2/<n>`, `3/<a>/<n>`, `<ab>/<cd>/<n>`) of a
//! proxy already sit at the same paths below the native mount.

use axum::http::Method;

/// The native path (leading `/`, still percent-encoded) below the native
/// mount of `raw_path` (below the repository, leading `/`, as sent).
pub fn native_path(method: &Method, raw_path: &str) -> String {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return raw_path.to_string();
    }
    if let Some(rest) = raw_path.strip_prefix("/crates/") {
        let parts: Vec<&str> = rest.split('/').collect();
        if let [name, version, "download"] = parts.as_slice() {
            if !name.is_empty() && !version.is_empty() {
                return format!("/api/v1/crates/{name}/{version}/download");
            }
        }
    }
    raw_path.to_string()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_map_onto_the_native_route() {
        assert_eq!(
            native_path(&Method::GET, "/crates/serde/1.0.0/download"),
            "/api/v1/crates/serde/1.0.0/download"
        );
        assert_eq!(
            native_path(&Method::HEAD, "/crates/serde/1.0.0/download"),
            "/api/v1/crates/serde/1.0.0/download"
        );
        assert_eq!(
            native_path(&Method::GET, "/crates/serde/1.0.0"),
            "/crates/serde/1.0.0"
        );
        assert_eq!(native_path(&Method::GET, "/se/rd/serde"), "/se/rd/serde");
        assert_eq!(
            native_path(&Method::PUT, "/crates/a/1/download"),
            "/crates/a/1/download"
        );
    }
}
