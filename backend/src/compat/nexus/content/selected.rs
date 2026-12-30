//! Reads allowed only through a content-selector privilege
//! (REQ-NEXUS-SECURITY-024).
//!
//! Content-selector grants are per asset path and are not projected onto
//! the native permissions (the native layer has no path-level grant), so the
//! native route would hide the repository from such a caller. Once the
//! dispatcher has matched the selector, a `GET`/`HEAD` of a stored asset of a
//! hosted repository is answered here from the stored blob, with the same
//! validators and disposition as a forwarded read. Anything else (no stored
//! asset, groups, proxies, writes) still goes to the native route, which
//! answers as it does for a caller without access.

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::Response,
};
use chrono::{DateTime, Utc};

use crate::api::SharedState;
use crate::compat::nexus::repos::formats::NexusType;
use crate::compat::nexus::repos::handlers;

use super::headers::{self, Stored};

/// Whether a request the selector allowed is answered here.
pub fn applies(kind: NexusType, method: &Method) -> bool {
    kind == NexusType::Hosted && matches!(*method, Method::GET | Method::HEAD)
}

type Row = (String, String, i64, Option<String>, String, DateTime<Utc>);

/// The stored asset at `path` (leading `/`) as a response, `None` when
/// nothing is stored there or it cannot be read.
pub(crate) async fn serve(
    state: &SharedState,
    repo: &handlers::Resolved,
    method: &Method,
    path: &str,
    request: &mut Request,
) -> Option<Response> {
    let bare = path.trim_start_matches('/');
    let row: Option<Row> = arsenal_store::query_as(
        "SELECT storage_key, content_type, size_bytes, checksum_sha1, checksum_sha256, updated_at \
           FROM artifacts \
          WHERE repository_id = $1 AND path IN ($2, '/' || $2) AND is_deleted = false \
          ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(repo.repo.id)
    .bind(bare)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let (key, content_type, size, sha1, sha256, at) = row?;
    let stored = Stored::new(sha1.as_deref(), &sha256, at);
    if headers::Conditions::take(request).fresh(&stored) {
        return Some(headers::not_modified(&stored));
    }
    let body = if *method == Method::HEAD {
        Body::empty()
    } else {
        let storage = state.storage_for_repo(&repo.repo.storage_location()).ok()?;
        match storage.get_stream(&key).await {
            Ok(stream) => Body::from_stream(stream),
            Err(e) => {
                tracing::warn!(repo = %repo.repo.key, path = %bare, error = %e,
                    "nexus: selected asset unreadable");
                return None;
            }
        }
    };
    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size.max(0)));
    let disposition = repo.content_disposition();
    Some(headers::apply(resp, &stored, disposition.as_deref()))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_hosted_reads_are_served_here() {
        assert!(applies(NexusType::Hosted, &Method::GET));
        assert!(applies(NexusType::Hosted, &Method::HEAD));
        assert!(!applies(NexusType::Hosted, &Method::PUT));
        assert!(!applies(NexusType::Proxy, &Method::GET));
        assert!(!applies(NexusType::Group, &Method::GET));
    }
}
