//! Local-only peer check. A normal registry pull may fetch from another site,
//! which cannot establish that the object already exists at this site.
use super::*;

pub(crate) async fn manifest_held(
    State(state): State<SharedState>,
    Extension(auth): Extension<Option<crate::api::middleware::auth::AuthExtension>>,
    Path((key, digest)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let (_, repo) = match authorize_oci_replication_write(&state, auth, &headers, &key).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let value = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let Some(image) = value(REPLICATION_IMAGE_HEADER) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(reference) = value(REPLICATION_REFERENCE_HEADER) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !is_digest_reference(&digest)
        || !is_valid_replication_image_name(image)
        || !is_valid_replication_reference(reference, &digest)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let indexed = resolve_indexed_manifest_digest(&state.db, repo.id, image, reference).await;
    match indexed {
        // A newer publication at the other site must not be overwritten by
        // a reconciliation pass for an older completed delivery.
        Ok(Some(held)) if held != digest => return StatusCode::CONFLICT.into_response(),
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return oci_db_error(&e),
    }
    let storage_key = manifest_storage_key(&digest);
    let artifact = arsenal_store::query_scalar::<_, Uuid>(
        "SELECT id FROM artifacts WHERE repository_id = $1 AND path = $2
         AND is_deleted = false AND checksum_sha256 = $3 AND storage_key = $4",
    )
    .bind(repo.id)
    .bind(format!("v2/{image}/manifests/{reference}"))
    .bind(digest.trim_start_matches("sha256:"))
    .bind(&storage_key)
    .fetch_optional(&state.db)
    .await;
    match artifact {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return oci_db_error(&e),
    }
    let storage = match state.storage_for_repo_or_500(&repo.storage_location()) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match storage.exists(&storage_key).await {
        Ok(true) => Response::builder()
            .status(StatusCode::OK)
            .header("Docker-Content-Digest", &digest)
            .body(Body::empty())
            .unwrap(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[cfg(ak_test_shard = "handlers-1")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::test_db_helpers as tdh;

    #[tokio::test]
    async fn oci_mirror_manifest_check_requires_local_bytes_and_the_right_tag() {
        let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
            return;
        };
        let body = format!(r#"{{"fixture":"{}"}}"#, Uuid::new_v4());
        let digest = compute_sha256(body.as_bytes());
        let storage_key = manifest_storage_key(&digest);
        let storage = fx
            .state
            .storage_for_repo(&fx.repo_info("local", None).storage_location())
            .unwrap();
        let probe = |digest: String, peer: bool| {
            let mut headers = HeaderMap::new();
            if peer {
                headers.insert("x-artifact-keeper-replication", "true".parse().unwrap());
            }
            headers.insert("x-oci-image", "org/image".parse().unwrap());
            headers.insert("x-oci-reference", "stable".parse().unwrap());
            manifest_held(
                State(fx.state.clone()),
                Extension(Some(tdh::make_auth(fx.user_id, &fx.username))),
                Path((fx.repo_key.clone(), digest)),
                headers,
            )
        };
        arsenal_store::query("INSERT INTO artifacts (repository_id, path, name, size_bytes, checksum_sha256, content_type, storage_key)
            VALUES ($1, 'v2/org/image/manifests/stable', 'image', 3, $2, 'application/octet-stream', $3)")
            .bind(fx.repo_id).bind(digest.trim_start_matches("sha256:")).bind(&storage_key)
            .execute(&fx.pool).await.unwrap();
        storage
            .put(&storage_key, body.into_bytes().into())
            .await
            .unwrap();
        let missing_tag = probe(digest.clone(), true).await;
        arsenal_store::query("INSERT INTO oci_tags (repository_id,name,tag,manifest_digest) VALUES ($1, 'org/image','stable',$2)")
            .bind(fx.repo_id).bind(&digest).execute(&fx.pool).await.unwrap();
        let denied = probe(digest.clone(), false).await;
        let different = probe(compute_sha256(b"older"), true).await;
        let held = probe(digest.clone(), true).await;
        storage.delete(&storage_key).await.unwrap();
        let missing_object = probe(digest.clone(), true).await;
        arsenal_store::query("DELETE FROM oci_tags WHERE repository_id = $1")
            .bind(fx.repo_id)
            .execute(&fx.pool)
            .await
            .unwrap();
        fx.teardown().await;
        assert_eq!(missing_tag.status(), StatusCode::NOT_FOUND);
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert_eq!(different.status(), StatusCode::CONFLICT);
        assert_eq!(held.status(), StatusCode::OK);
        assert_eq!(held.headers()["docker-content-digest"], digest);
        assert_eq!(missing_object.status(), StatusCode::NOT_FOUND);
    }
}
