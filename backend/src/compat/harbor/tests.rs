use super::*;
use crate::{api::handlers::test_db_helpers as tdh, models::access_scope::AccessScope};
use axum::body::Body;

fn client(fx: &tdh::Fixture, user: AuthExtension) -> Router {
    endpoints()
        .layer(Extension(auth::CompatPrincipal::User(user)))
        .layer(middleware::from_fn(envelope))
        .with_state(fx.state.clone())
}

async fn call(app: &Router, method: &str, path: &str, body: Value) -> (Status, Value, HeaderMap) {
    let req = Request::builder()
        .method(method)
        .uri(format!("/api/v2.0{path}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let (status, bytes, headers) = tdh::send_with_headers(app.clone(), req).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or_default(),
        headers,
    )
}
async fn read(app: &Router, path: &str) -> Value {
    let (status, data, _) = call(app, "GET", path, Value::Null).await;
    assert_eq!(status, Status::OK, "{path} failed with {data}");
    data
}
#[tokio::test]
async fn ping_is_public_management_requires_auth_and_a_harbor_challenge() {
    let state = tdh::build_state(tdh::lazy_pool(), "/tmp");
    let app = routes(&state).with_state(state);
    let req = Request::builder()
        .uri("/api/v2.0/ping")
        .body(Body::empty())
        .unwrap();
    let (status, pong) = tdh::send(app.clone(), req).await;
    assert_eq!(status, Status::OK);
    assert_eq!(&pong[..], b"Pong");
    let (status, body, headers) = call(&app, "GET", "/projects", Value::Null).await;
    assert_eq!(status, Status::UNAUTHORIZED);
    assert!(headers.contains_key(header::WWW_AUTHENTICATE));
    assert_eq!(body["errors"][0]["code"], "UNAUTHORIZED");
}

#[test]
fn page_links_keep_filters_and_exact_counts() {
    let uri = "/api/v2.0/projects?q=name%3D~demo&page_size=1&page=2"
        .parse()
        .unwrap();
    let query = List {
        page: Some(2),
        page_size: Some(1),
        ..Default::default()
    };
    let resp = query
        .send(uri, vec![json!({}), json!({}), json!({})], &[])
        .unwrap();
    assert_eq!(resp.headers()["x-total-count"], "3");
    let links = resp.headers()["link"].to_str().unwrap();
    assert!(links.contains("page=1>") && links.contains("page=3>"));
    assert!(links.contains("q=name%3D"));
    let invalid = List {
        page_size: Some(0),
        ..Default::default()
    };
    assert!(invalid.send(Uri::from_static("/"), vec![], &[]).is_err());
}
async fn seed(fx: &tdh::Fixture, name: &str, tag: &str, digit: &str) -> String {
    let checksum = digit.repeat(64);
    let digest = format!("sha256:{checksum}");
    arsenal_store::query("INSERT INTO oci_tags (repository_id,name,tag,manifest_digest,manifest_content_type) VALUES ($1,$2,$3,$4,'application/vnd.oci.image.manifest.v1+json')")
        .bind(fx.repo_id)
        .bind(name)
        .bind(tag)
        .bind(&digest)
        .execute(&fx.pool)
        .await.unwrap();
    let path = format!("v2/{name}/manifests/{tag}");
    arsenal_store::query("INSERT INTO artifacts (repository_id,path,name,size_bytes,storage_key,checksum_sha256,content_type) VALUES ($1,$2,$3,30,$2,$4,'application/vnd.oci.image.manifest.v1+json')")
        .bind(fx.repo_id)
        .bind(path)
        .bind(name)
        .bind(checksum)
        .execute(&fx.pool)
        .await.unwrap();
    digest
}

#[tokio::test]
async fn projects_nested_images_tags_and_labels_share_native_rows() {
    let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
        return;
    };
    let digest = seed(&fx, "team/app", "latest", "b").await;
    seed(&fx, "team/app", "v1", "b").await;
    seed(&fx, "team/app", "v2", "c").await;
    let app = client(&fx, tdh::admin_auth(fx.user_id, &fx.username));
    let project = format!("/projects/{}", fx.repo_key);
    let p = read(&app, &project).await;
    assert_eq!(p["repo_count"], 1);
    let key = p["project_id"].as_i64().unwrap();
    assert_eq!(
        read(&app, &format!("/projects/{key}")).await["name"],
        fx.repo_key
    );
    assert!((1..=i64::from(i32::MAX)).contains(&key));
    let repos = read(&app, &format!("{project}/repositories")).await;
    assert_eq!(repos[0]["artifact_count"], 2);
    let summary = read(&app, &format!("{project}/summary")).await;
    assert_eq!(summary["artifact_count"], 2);
    let search = read(&app, &format!("/search?q={}%2Fteam", fx.repo_key)).await;
    assert_eq!(
        search["repository"][0]["repository_name"],
        format!("{}/team/app", fx.repo_key)
    );
    let root = format!("{project}/repositories/team%252Fapp/artifacts");
    let (_, items, headers) = call(&app, "GET", &format!("{root}?page_size=1"), Value::Null).await;
    assert_eq!(headers["x-total-count"], "2");
    assert_eq!(items.as_array().unwrap().len(), 1);
    let path = format!("{root}/{digest}");
    let by_tag = read(&app, &format!("{root}/latest")).await;
    assert_eq!(by_tag["digest"], digest);
    assert_eq!(by_tag["size"], 30);
    assert_eq!(read(&app, &path).await, by_tag);
    assert_eq!(
        read(&app, &format!("{path}/tags"))
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let (status, def, _) = call(
        &app,
        "POST",
        "/labels",
        json!({"project_id":key,"scope":"p","name":"release","color":"#abcd00"}),
    )
    .await;
    assert_eq!(status, Status::CREATED, "{def}");
    let number = def["id"].as_i64().unwrap();
    let filtered = read(&app, &format!("/labels?q=project_id%3D{key}")).await;
    assert_eq!(filtered[0]["id"], number);
    assert_eq!(
        read(&app, "/labels?q=project_id%3Dinvalid").await,
        json!([])
    );
    let link = format!("{path}/labels");
    assert_eq!(
        call(&app, "POST", &link, json!({"id":number})).await.0,
        Status::OK
    );
    assert_eq!(
        read(&app, &format!("{path}?with_label=true")).await["labels"][0]["name"],
        "release"
    );
    let renamed = json!({"project_id":key,"scope":"p","name":"approved","color":"#000000"});
    assert_eq!(
        call(&app, "PUT", &format!("/labels/{number}"), renamed)
            .await
            .0,
        Status::OK
    );
    let labeled = read(&app, &format!("{path}?with_label=true")).await;
    assert_eq!(labeled["labels"][0]["id"], number);
    assert_eq!(labeled["labels"][0]["name"], "approved");
    assert_eq!(
        call(&app, "DELETE", &format!("/labels/{number}"), Value::Null)
            .await
            .0,
        Status::CONFLICT
    );
    assert_eq!(
        call(&app, "DELETE", &format!("{link}/{number}"), Value::Null)
            .await
            .0,
        Status::OK
    );
    assert_eq!(
        call(&app, "DELETE", &format!("/labels/{number}"), Value::Null)
            .await
            .0,
        Status::OK
    );
    fx.teardown().await;
}

#[tokio::test]
async fn scoped_admin_cannot_read_other_projects_or_manage_robots() {
    let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
        return;
    };
    let mut user = tdh::admin_auth(fx.user_id, &fx.username);
    user.allowed_repo_ids = AccessScope::Restricted(vec![]);
    let app = client(&fx, user);
    assert_eq!(read(&app, "/projects").await, json!([]));
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("/projects/{}", fx.repo_key),
            Value::Null
        )
        .await
        .0,
        Status::NOT_FOUND
    );
    assert_eq!(
        call(&app, "GET", "/robots", Value::Null).await.0,
        Status::FORBIDDEN
    );
    let mut reader = tdh::make_auth(fx.user_id, &fx.username);
    reader.scopes = Some(vec!["read:artifacts".into()]);
    let app = client(&fx, reader);
    assert_eq!(
        call(
            &app,
            "POST",
            "/projects",
            json!({"project_name":"not-allowed"})
        )
        .await
        .0,
        Status::FORBIDDEN
    );
    fx.teardown().await;
}

#[tokio::test]
async fn robot_is_limited_to_one_project_and_never_returns_a_secret_on_read() {
    let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
        return;
    };
    let app = client(&fx, tdh::admin_auth(fx.user_id, &fx.username));
    let name = format!("job-{}", Uuid::new_v4().simple());
    let mut body = json!({"name":name,"duration":2,"level":"project","permissions":[{"kind":"project",
        "namespace":"*","access":[{"resource":"repository","action":"pull"}]}]});
    assert_eq!(
        call(&app, "POST", "/robots", body.clone()).await.0,
        Status::NOT_IMPLEMENTED
    );
    body["permissions"][0]["namespace"] = json!(fx.repo_key);
    let (status, robot, headers) = call(&app, "POST", "/robots", body).await;
    assert_eq!(status, Status::CREATED);
    assert_eq!(headers["cache-control"], "no-store");
    assert!(robot["secret"].as_str().is_some_and(|s| !s.is_empty()));
    let listing = read(
        &app,
        &format!("/robots?q=name%3D{}", robot["name"].as_str().unwrap()),
    )
    .await;
    assert_eq!(listing[0]["id"], robot["id"]);
    assert_eq!(listing[0]["permissions"][0]["namespace"], fx.repo_key);
    assert!(listing[0].get("secret").is_none());
    let path = format!("/robots/{}", robot["id"]);
    let info = read(&app, &path).await;
    assert!(info.get("secret").is_none());
    assert_eq!(info["permissions"][0]["namespace"], fx.repo_key);
    let protected = routes(&fx.state).with_state(fx.state.clone());
    let credential = tdh::basic_auth(
        robot["name"].as_str().unwrap(),
        robot["secret"].as_str().unwrap(),
    );
    let accessible = || {
        let req = Request::builder()
            .uri("/api/v2.0/projects")
            .header(header::AUTHORIZATION, &credential)
            .body(Body::empty())
            .unwrap();
        tdh::send(protected.clone(), req)
    };
    let (status, data) = accessible().await;
    assert_eq!(status, Status::OK);
    let visible: Vec<Value> = serde_json::from_slice(&data).unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0]["name"], fx.repo_key);
    assert_eq!(
        call(&app, "PUT", &path, json!({"disable":true})).await.0,
        Status::OK
    );
    assert_eq!(read(&app, &path).await["disable"], true);
    assert_eq!(accessible().await.0, Status::UNAUTHORIZED);
    assert_eq!(call(&app, "DELETE", &path, Value::Null).await.0, Status::OK);
    assert_eq!(
        call(&app, "GET", &path, Value::Null).await.0,
        Status::NOT_FOUND
    );
    fx.teardown().await;
}

#[tokio::test]
async fn incomplete_scan_never_reports_a_clean_image() {
    let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
        return;
    };
    let digest = seed(&fx, "team/app", "v1", "c").await;
    let app = client(&fx, tdh::admin_auth(fx.user_id, &fx.username));
    let path = format!(
        "/projects/{}/repositories/team%2Fapp/artifacts/{digest}",
        fx.repo_key
    );
    let status_path = format!("{path}?with_scan_overview=true");
    let report_path = format!("{path}/additions/vulnerabilities");
    let mime = "application/vnd.security.vulnerability.report; version=1.1";
    assert_eq!(read(&app, &status_path).await["scan_overview"], json!({}));
    let scan_id: Uuid = arsenal_store::query_scalar(
        "INSERT INTO scan_results (artifact_id,repository_id,scan_type,status,checksum_sha256,scan_completeness) \
        SELECT id,repository_id,'image','completed',checksum_sha256,'partial' FROM artifacts \
        WHERE repository_id=$1 AND path='v2/team/app/manifests/v1' RETURNING id"
    )
    .bind(fx.repo_id)
    .fetch_one(&fx.pool)
    .await.unwrap();
    let data = read(&app, &status_path).await;
    assert_eq!(data["scan_overview"][mime]["scan_status"], "Error");
    assert!(data["scan_overview"][mime].get("summary").is_none());
    assert_eq!(
        call(&app, "GET", &report_path, Value::Null).await.0,
        Status::PRECONDITION_FAILED
    );
    arsenal_store::query("UPDATE scan_results SET scan_completeness='complete' WHERE id=$1")
        .bind(scan_id)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        read(&app, &status_path).await["scan_overview"][mime]["scan_status"],
        "Success"
    );
    let report = read(&app, &report_path).await;
    assert_eq!(report[mime]["artifact"]["digest"], digest);
    assert_eq!(report[mime]["vulnerabilities"], json!([]));
    arsenal_store::query("UPDATE scan_results SET checksum_sha256=$2 WHERE id=$1")
        .bind(scan_id)
        .bind("d".repeat(64))
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        call(&app, "GET", &report_path, Value::Null).await.0,
        Status::NOT_FOUND
    );
    fx.teardown().await;
}

#[tokio::test]
async fn native_project_created_private_and_updated_by_number() {
    let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
        return;
    };
    let app = client(&fx, tdh::admin_auth(fx.user_id, &fx.username));
    let name = format!("harbor-{}", Uuid::new_v4().simple());
    let body = json!({"project_name":name, "storage_limit":1048576});
    let (status, data, headers) = call(&app, "POST", "/projects", body).await;
    assert_eq!(status, Status::CREATED, "{data}");
    let project = format!("/projects/{}", data["project_id"]);
    assert_eq!(headers["location"], format!("/api/v2.0{project}"));
    assert_eq!(read(&app, &project).await["metadata"]["public"], "false");
    assert_eq!(
        read(&app, &format!("{project}/summary")).await["quota"]["hard"]["storage"],
        1048576
    );
    let change = json!({"metadata":{"public":"true"}, "storage_limit":-1});
    assert_eq!(call(&app, "PUT", &project, change).await.0, Status::OK);
    let repo = fx
        .state
        .create_repository_service()
        .get_by_key(&name)
        .await
        .unwrap();
    assert_eq!(repo.visibility, RepositoryVisibility::Public);
    assert_eq!(repo.quota_bytes, None);
    arsenal_store::query("DELETE FROM repositories WHERE id=$1")
        .bind(repo.id)
        .execute(&fx.pool)
        .await
        .unwrap();
    fx.teardown().await;
}

#[tokio::test]
async fn native_manifest_retag_conflict_and_delete() {
    use crate::{api::handlers::oci_v2, services::auth_service::AuthService};
    use std::sync::Arc;
    let Some(fx) = tdh::Fixture::setup("local", "docker").await else {
        return;
    };
    tdh::grant_repo_actions(
        &fx.pool,
        fx.repo_id,
        fx.user_id,
        &["read", "write", "delete"],
    )
    .await;
    let service = AuthService::new(fx.state.db.clone(), Arc::new(fx.state.config.clone()));
    let (token, _) = service
        .generate_api_token(fx.user_id, "harbor-retag", vec!["*".into()], None)
        .await
        .unwrap();
    let auth = tdh::basic_auth(&fx.username, &token);
    let oci = oci_v2::router(None).with_state(fx.state.clone());
    let endpoint = format!("/{}/hello", fx.repo_key);
    let config = r#"{"architecture":"amd64","os":"linux"}"#;
    let config_digest = format!("sha256:{:x}", Sha256::digest(config.as_bytes()));
    let upload = Request::builder()
        .method("POST")
        .uri(format!("{endpoint}/blobs/uploads/?digest={config_digest}"))
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(config))
        .unwrap();
    assert_eq!(tdh::send(oci.clone(), upload).await.0, Status::CREATED);
    let media = "application/vnd.oci.image.manifest.v1+json";
    let manifest = json!({
        "schemaVersion":2, "mediaType":media, "layers":[],
        "config":{"mediaType":"application/vnd.oci.image.config.v1+json","digest":config_digest,"size":config.len()}
    }).to_string();
    let digest = format!("sha256:{:x}", Sha256::digest(manifest.as_bytes()));
    let push = Request::builder()
        .method("PUT")
        .uri(format!("{endpoint}/manifests/v1"))
        .header(header::AUTHORIZATION, &auth)
        .header(header::CONTENT_TYPE, media)
        .body(Body::from(manifest))
        .unwrap();
    assert_eq!(tdh::send(oci.clone(), push).await.0, Status::CREATED);
    let app = routes(&fx.state).with_state(fx.state.clone());
    let artifact = format!(
        "/api/v2.0/projects/{}/repositories/hello/artifacts/{digest}",
        fx.repo_key
    );
    let ask = |method: &str, suffix: &str| {
        let req = Request::builder()
            .method(method)
            .uri(format!("{artifact}{suffix}"))
            .header(header::AUTHORIZATION, &auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"name":"release"}).to_string()))
            .unwrap();
        tdh::send(app.clone(), req)
    };
    assert_eq!(ask("POST", "/tags").await.0, Status::CREATED);
    assert_eq!(ask("POST", "/tags").await.0, Status::CONFLICT);
    let stale = Request::builder()
        .method("DELETE")
        .uri(format!("{endpoint}/manifests/release"))
        .header(header::AUTHORIZATION, &auth)
        .header(header::IF_MATCH, "\"different\"")
        .body(Body::empty())
        .unwrap();
    assert_eq!(tdh::send(oci, stale).await.0, Status::PRECONDITION_FAILED);
    assert_eq!(ask("DELETE", "/tags/release").await.0, Status::OK);
    let (status, bytes) = ask("GET", "/tags").await;
    assert_eq!(status, Status::OK);
    let tags: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0]["name"], "v1");
    assert_eq!(ask("DELETE", "").await.0, Status::OK);
    assert_eq!(ask("GET", "").await.0, Status::NOT_FOUND);
    fx.teardown().await;
}
