//! Storage API extensions of the compat wave "core" (`?stats`, `?list`,
//! trash, summary, ...). Each concern lives in its own file; this module
//! declares them and holds the one entry point the storage API calls
//! ([`intercept`], plan 3.1).

pub mod archive;
pub mod checksum;
pub mod copy_meta;
pub mod list;
pub mod metadata;
pub mod migrations;
pub mod misc;
pub mod packages;
pub mod push;
pub mod stats;
pub mod summary;
pub mod trash;
pub mod tree;

use axum::response::Response;

use crate::api::SharedState;

use super::error::ArtifactoryError;
use super::storage::{Node, Target};

type ApiResult<T> = std::result::Result<T, ArtifactoryError>;

/// One resolved storage-API GET, as `storage.rs::serve` sees it once the
/// repository and the item are known.
pub(super) struct Request<'a> {
    pub state: &'a SharedState,
    pub target: &'a Target,
    /// `<host>/artifactory`.
    pub base: &'a str,
    /// Repository-relative path, no leading or trailing slash.
    pub path: &'a str,
    pub query: &'a [(String, Option<String>)],
}

impl<'a> Request<'a> {
    pub fn new(
        state: &'a SharedState,
        target: &'a Target,
        base: &'a str,
        path: &'a str,
        query: &'a [(String, Option<String>)],
    ) -> Self {
        Self {
            state,
            target,
            base,
            path,
            query,
        }
    }

    /// Whether the query names `key` (with or without a value).
    pub fn has(&self, key: &str) -> bool {
        has_param(self.query, key)
    }

    /// Whether the query sets `key` to `1`/`true`.
    pub fn flag(&self, key: &str) -> bool {
        flag_param(self.query, key)
    }
}

/// The query names `key`.
pub fn has_param(query: &[(String, Option<String>)], key: &str) -> bool {
    query.iter().any(|(k, _)| k == key)
}

/// The query sets `key` to `1` or `true` (case-insensitive).
pub fn flag_param(query: &[(String, Option<String>)], key: &str) -> bool {
    query.iter().any(|(k, v)| {
        k == key
            && v.as_deref()
                .map(str::trim)
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    })
}

/// The storage-API GET parameters this wave serves; `None` hands the request
/// back to the MVP handler.
pub(super) async fn intercept(req: &Request<'_>, node: &Node) -> ApiResult<Option<Response>> {
    if req.has("lastModified") {
        return list::last_modified(req, node).await.map(Some);
    }
    if req.has("list") {
        return list::list(req, node).await.map(Some);
    }
    Ok(None)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn q(pairs: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
            .collect()
    }

    #[test]
    fn params_and_flags() {
        let query = q(&[
            ("list", None),
            ("deep", Some("1")),
            ("listFolders", Some("TRUE")),
            ("mdTimestamps", Some("0")),
        ]);
        assert!(has_param(&query, "list"));
        assert!(!has_param(&query, "stats"));
        assert!(flag_param(&query, "deep"));
        assert!(flag_param(&query, "listFolders"));
        assert!(!flag_param(&query, "mdTimestamps"));
        assert!(!flag_param(&query, "list"));
        assert!(!flag_param(&query, "includeRootPath"));
    }
}
