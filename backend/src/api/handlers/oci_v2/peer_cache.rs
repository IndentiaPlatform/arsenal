//! Offer a local pull-through copy to an authenticated replication writer.
//! A sidecar is only a hint. Recheck access and stream the bytes through
//! upload staging before the normal digest, storage and quota checks.
use super::*;
use crate::api::middleware::auth::AuthExtension;

struct Candidate {
    key: String,
    path: String,
    size: u64,
}

async fn candidate(
    state: &SharedState,
    auth: &AuthExtension,
    repo_id: Uuid,
    headers: &HeaderMap,
    digest: &str,
) -> Option<Candidate> {
    let image = headers.get(REPLICATION_IMAGE_HEADER)?.to_str().ok()?;
    if !is_valid_replication_image_name(image) || Sha256Digest::parse_digest_param(digest).is_err()
    {
        return None;
    }
    auth.require_scope("read:artifacts").ok()?;
    let proxy = state.proxy_service.as_ref()?;
    let routing = crate::compat::repos::docker_routing::load(&state.db, repo_id)
        .await
        .ok()?;
    let peer = pinned_remote(state, &routing.fallback?, routing.remote_id?, image)
        .await
        .ok()??;
    let path = remote_blob_cache_path(&peer, digest)?;
    crate::api::handlers::repositories::require_repo_action(
        auth,
        peer.id,
        "read",
        &state.permission_service,
    )
    .await
    .ok()?;
    let size = proxy.fresh_cached_size(&peer.key, &path).await?;
    proxy_helpers::evaluate_curation_lookup(
        &state.db,
        peer.id,
        &peer.key,
        &peer.repo_type,
        &peer.image,
        None,
    )
    .await
    .ok()?;
    enforce_blob_scan_reblock(state, &None, &peer, &canonical_blob_lookup_digest(digest))
        .await
        .ok()?;
    proxy.cache_origin_policy_gate(&peer.key).await.ok()?;
    proxy.cache_quarantine_gate(&peer.key, &path).await.ok()?;
    Some(Candidate {
        key: peer.key,
        path,
        size,
    })
}

pub(super) async fn not_held(
    state: &SharedState,
    auth: &AuthExtension,
    repo_id: Uuid,
    headers: &HeaderMap,
    digest: &str,
) -> Response {
    let mut response = oci_replication_stage::not_held(state, repo_id, digest).await;
    if let Some(hit) = candidate(state, auth, repo_id, headers, digest).await {
        response
            .headers_mut()
            .insert(BLOB_CACHE_HEADER, hit.size.into());
    }
    response
}

pub(super) async fn stage(
    state: &SharedState,
    auth: &AuthExtension,
    repo_id: Uuid,
    headers: &HeaderMap,
    digest: &str,
) -> Option<oci_replication_stage::ReceivedBlob> {
    let expected = headers
        .get(BLOB_CACHE_HEADER)?
        .to_str()
        .ok()?
        .parse::<u64>()
        .ok()?;
    let hit = candidate(state, auth, repo_id, headers, digest).await?;
    if hit.size != expected {
        return None;
    }
    // Local storage only. Never fetch the candidate from upstream on a miss.
    let (_, stream) = state
        .proxy_service
        .as_ref()?
        .cached_body_stream_ignoring_expiry(&hit.key, &hit.path)
        .await
        .ok()??;
    let received = oci_replication_stage::stage_separately(state, stream)
        .await
        .ok()?;
    (u64::try_from(received.staged.size_bytes()).ok()? == expected).then_some(received)
}
