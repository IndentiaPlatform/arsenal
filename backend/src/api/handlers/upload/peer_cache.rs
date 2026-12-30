//! Package reuse is local to the receiving site. Only consider remote members
//! of the same virtual repository as the hosted destination, at the exact
//! artifact path. No URL, storage key or remote name comes from the sender.
use super::*;
use crate::models::repository::{Repository, RepositoryType};
use crate::services::peer_transfer::PACKAGE_CACHE_HEADER;
use tokio::io::AsyncReadExt;

async fn verified_copy(
    state: &SharedState,
    auth: &AuthExtension,
    repo: &Repository,
    path: &str,
    size: i64,
    checksum: &str,
) -> Option<proxy_helpers::StagedUpload> {
    let proxy = state.proxy_service.as_ref()?;
    auth.require_scope("read:artifacts").ok()?;
    if repo.repo_type != RepositoryType::Local
        || size <= 0
        || checksum.len() != 64
        || !checksum.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    // Bound the work for repositories in many groups. A miss always has
    // the original upload path available.
    let members: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT DISTINCT r.id FROM virtual_repo_members h
         JOIN virtual_repo_members m ON m.virtual_repo_id=h.virtual_repo_id
         JOIN repositories r ON r.id=m.member_repo_id
         WHERE h.member_repo_id=$1 AND r.repo_type='remote' AND r.format=$2
         ORDER BY r.id LIMIT 8",
    )
    .bind(repo.id)
    .bind(repo.format.as_key())
    .fetch_all(&state.db)
    .await
    .ok()?;
    let service = RepositoryService::new(state.db.clone());
    for id in members {
        if require_repo_action(auth, id, "read", &state.permission_service)
            .await
            .is_err()
        {
            continue;
        }
        let Ok(remote) = service.get_by_id(id).await else {
            continue;
        };
        let key = &remote.key;
        // A path alone cannot express a format-specific curation decision.
        if remote.curation_enabled
            || remote.repo_type != RepositoryType::Remote
            || remote.format != repo.format
            || proxy.fresh_cached_size(key, path).await != Some(size as u64)
            || proxy.cache_origin_policy_gate(key).await.is_err()
            || proxy.cache_quarantine_gate(key, path).await.is_err()
            || !proxy_helpers::cache_scan_allows_redirect(state, proxy, key, path).await
        {
            continue;
        }
        let Ok(Some((meta, stream))) = proxy.cached_body_stream_ignoring_expiry(key, path).await
        else {
            continue;
        };
        if meta.size_bytes != size
            || meta.content_encoding.is_some()
            || !meta.checksum_sha256.eq_ignore_ascii_case(checksum)
            || meta
                .quarantine_until
                .is_some_and(|until| until > chrono::Utc::now())
        {
            continue;
        }
        // Never trust the sidecar alone. Stage and verify the whole file
        // before filling even the first chunk of a resumable session.
        let (staged, actual) = proxy_helpers::stage_stream_content_addressed(state, stream)
            .await
            .ok()?;
        if staged.size_bytes() == size && actual.sha256.eq_ignore_ascii_case(checksum) {
            return Some(staged);
        }
        return None;
    }
    None
}

/// Small files keep the normal single-upload semantics and metadata headers.
/// A separate POST prevents an old server treating an empty body as a PUT.
pub(super) async fn direct(
    State(state): State<SharedState>,
    Extension(auth): Extension<AuthExtension>,
    Path(key): Path<String>,
    mut headers: HeaderMap,
) -> Result<Response, Response> {
    let miss = || StatusCode::NOT_FOUND.into_response();
    if !crate::api::handlers::trusted_peer_replication(&auth, &headers) {
        return Err(miss());
    }
    auth.require_scope("write:artifacts")
        .map_err(IntoResponse::into_response)?;
    let value = |name: &str| headers.get(name)?.to_str().ok();
    let path = value("x-artifact-path").ok_or_else(miss)?.to_owned();
    upload_service::validate_artifact_path(&path).map_err(map_upload_err)?;
    let size = value(PACKAGE_CACHE_HEADER)
        .and_then(|v| v.parse().ok())
        .ok_or_else(miss)?;
    let checksum = value("x-checksum-sha256").ok_or_else(miss)?.to_owned();
    let (_, repo) =
        crate::api::handlers::repositories::authorize_generic_upload(&state, &auth, &key).await?;
    let staged = verified_copy(&state, &auth, &repo, &path, size, &checksum)
        .await
        .ok_or_else(miss)?;
    let stream = proxy_helpers::open_staged_upload_stream(&staged).await?;
    headers.remove(axum::http::header::CONTENT_LENGTH);
    let mut response = crate::api::handlers::repositories::upload_artifact(
        State(state),
        Extension(Some(auth)),
        Path((key, path)),
        headers,
        Body::from_stream(stream),
    )
    .await?;
    response
        .headers_mut()
        .insert(PACKAGE_CACHE_HEADER, checksum.parse().map_err(|_| miss())?);
    Ok(response)
}

/// A cache hit supplies the session's bytes. The worker must still complete
/// it, so normal checksum verification and package finalization always run.
pub(super) async fn fill(
    state: &SharedState,
    auth: &AuthExtension,
    repo: &Repository,
    session: &upload_service::UploadSession,
) -> Option<()> {
    let staged = verified_copy(
        state,
        auth,
        repo,
        &session.artifact_path,
        session.total_size,
        &session.checksum_sha256,
    )
    .await?;
    let storage = staging_storage(state, repo.id).await.ok()?;
    let mut file = tokio::fs::File::open(staged.path()).await.ok()?;
    for index in 0..session.total_chunks {
        let offset = i64::from(index) * i64::from(session.chunk_size);
        let len = (session.total_size - offset).min(i64::from(session.chunk_size));
        let mut data = vec![0; usize::try_from(len).ok()?];
        file.read_exact(&mut data).await.ok()?;
        UploadService::upload_chunk(
            &state.db,
            storage.as_ref(),
            session.id,
            index,
            offset,
            data.into(),
            auth.user_id,
        )
        .await
        .ok()?;
    }
    Some(())
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::{repositories, test_db_helpers as tdh};
    use crate::services::{proxy_cache_scope::ProxyCacheScope, proxy_service::ProxyService};
    use crate::storage::StorageBackend;
    use bytes::Bytes;
    use http_body_util::{BodyExt, Limited};
    use sha2::{Digest, Sha256};
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn early_package_download_supplies_direct_and_chunked_replication() {
        let Some(mut dst) = tdh::Fixture::setup("local", "generic").await else {
            return;
        };
        let pool = arsenal_store::PoolOptions::new()
            .isolated(&Uuid::new_v4().to_string())
            .connect(&crate::testing::require_db_url().unwrap())
            .await
            .unwrap();
        let (user, name) = tdh::create_user(&pool).await;
        let (src, _, dir) = tdh::create_repo(&pool, "local", "generic").await;
        arsenal_store::query("UPDATE repositories SET key=$1 WHERE id=$2")
            .bind(&dst.repo_key)
            .bind(src)
            .execute(&pool)
            .await
            .unwrap();
        tdh::grant_repo_access(&pool, src, user).await;
        let source = tdh::build_state(pool.clone(), dir.to_str().unwrap());
        let peer = tdh::subscribe_push_peer(&pool, src, "early-file").await;
        let server = MockServer::start().await;
        let (rid, remote, tmp) = tdh::create_repo(&dst.pool, "remote", "generic").await;
        let (vid, _, group_dir) = tdh::create_repo(&dst.pool, "virtual", "generic").await;
        arsenal_store::query("UPDATE repositories SET upstream_url=$1 WHERE id=$2")
            .bind(server.uri())
            .bind(rid)
            .execute(&dst.pool)
            .await
            .unwrap();
        let service = RepositoryService::new(dst.pool.clone());
        service
            .add_virtual_member(vid, dst.repo_id, Some(1))
            .await
            .unwrap();
        service.add_virtual_member(vid, rid, Some(2)).await.unwrap();
        let repo = service.get_by_id(dst.repo_id).await.unwrap();
        let origin = service.get_by_id(rid).await.unwrap();
        let proxy = tdh::build_proxy_service_with_fs(dst.pool.clone(), tmp.to_str().unwrap());
        dst.state = tdh::build_state_with_proxy(
            dst.pool.clone(),
            dst.storage_dir.to_str().unwrap(),
            proxy.clone(),
        );
        let auth = tdh::admin_auth(dst.user_id, &dst.username);
        let app = Router::new()
            .nest("/api/v1/uploads", super::super::router())
            .nest("/api/v1/repositories", repositories::router())
            .layer(Extension(auth.clone()))
            .layer(Extension(Some(auth.clone())))
            .with_state(dst.state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let receiving = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for (file, chunked, damaged) in [
            ("tiny", false, false),
            ("metadata", true, false),
            ("damaged", false, true),
            ("repair", true, true),
        ] {
            let key = format!("releases/{file}.bin");
            let body = Bytes::from(vec![
                file.as_bytes()[0];
                if chunked { 8 * 1024 * 1024 + 17 } else { 51 }
            ]);
            let sum = format!("{:x}", Sha256::digest(&body));
            let published = repositories::upload_artifact(
                State(source.clone()),
                Extension(Some(tdh::make_auth(user, &name))),
                Path((dst.repo_key.clone(), key.clone())),
                HeaderMap::new(),
                Body::from(body.clone()),
            )
            .await
            .unwrap();
            assert_eq!(published.status(), StatusCode::CREATED);
            if chunked {
                arsenal_store::query("INSERT INTO artifact_metadata (artifact_id, format, metadata) SELECT id, 'generic', $3 FROM artifacts WHERE repository_id=$1 AND path=$2 ON CONFLICT (artifact_id) DO UPDATE SET metadata=EXCLUDED.metadata")
                    .bind(src).bind(&key).bind(serde_json::json!({"example":file})).execute(&pool).await.unwrap();
            }
            Mock::given(path(format!("/{key}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
                .expect(1)
                .mount(&server)
                .await;
            let download = proxy.fetch_artifact_streaming(&origin, &key).await.unwrap();
            let received = Limited::new(Body::from_stream(download.body), body.len())
                .collect()
                .await
                .unwrap()
                .to_bytes();
            assert_eq!(received, body);
            // The streaming cache writer can publish the sidecar after EOF.
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while proxy.fresh_cached_size(&remote, &key).await != Some(body.len() as u64) {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            let mut denied = auth.clone();
            denied.allowed_repo_ids =
                crate::models::access_scope::AccessScope::Restricted(vec![dst.repo_id]);
            assert!(
                verified_copy(&dst.state, &denied, &repo, &key, body.len() as i64, &sum)
                    .await
                    .is_none()
            );
            if damaged {
                let storage_key =
                    ProxyService::cache_storage_key(&ProxyCacheScope::unscoped(), &remote, &key)
                        .unwrap();
                proxy
                    .cache_storage_backend()
                    .put(&storage_key, Bytes::from(vec![0; body.len()]))
                    .await
                    .unwrap();
            }
            let sent =
                crate::services::sync_worker::deliver_test_artifact(&pool, peer, &endpoint).await;
            assert_eq!(sent, if damaged { body.len() as i64 } else { 0 }, "{file}");
            proxy.invalidate_cache_by_key(&remote, &key).await.unwrap();
            let (id, object, checksum): (Uuid,String,String) = arsenal_store::query_as(
                "SELECT id,storage_key,checksum_sha256 FROM artifacts WHERE repository_id=$1 AND path=$2 AND is_deleted=false")
                .bind(dst.repo_id).bind(&key).fetch_one(&dst.pool).await.unwrap();
            assert_eq!(checksum, sum);
            let hosted = crate::storage::filesystem::FilesystemStorage::new(&dst.storage_dir);
            assert_eq!(hosted.get(&object).await.unwrap(), body);
            if chunked {
                let meta: serde_json::Value = arsenal_store::query_scalar(
                    "SELECT metadata FROM artifact_metadata WHERE artifact_id=$1",
                )
                .bind(id)
                .fetch_one(&dst.pool)
                .await
                .unwrap();
                assert_eq!(meta["example"], file);
            }
        }
        receiving.abort();
        tdh::delete_push_peer(&pool, peer).await;
        tdh::cleanup(&pool, src, user).await;
        tdh::cleanup(&dst.pool, vid, dst.user_id).await;
        tdh::cleanup(&dst.pool, rid, dst.user_id).await;
        dst.teardown().await;
        for path in [tmp, dir, group_dir] {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}
