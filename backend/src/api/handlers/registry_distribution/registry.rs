//! OCI Distribution transport. The caller supplies only an alias, source and
//! tag. No caller-supplied URL, header, auth realm or filesystem path is used.
use std::{collections::HashSet, time::Duration};

use reqwest::{header, Client, Method, RequestBuilder, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{dragonfly::origin, AppError, Detail, Image, Result, Scope};
use crate::{
    config::secret_or_env,
    services::{
        http_client::{internal_service_client_builder, read_body_capped},
        proxy_service::ProxyService,
    },
};

const MANIFEST_LIMIT: usize = 8 * 1024 * 1024;
const ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json";
type Transfer<T> = std::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    pub id: String,
    registry: String,
    namespace: String,
    pub repository: String,
    #[serde(default)]
    pub on_push: bool,
    #[serde(skip_serializing)]
    username: Option<String>,
    #[serde(skip_serializing)]
    token_origin: Option<String>,
}

fn invalid_config() -> AppError {
    AppError::ServiceUnavailable("Invalid registry distribution configuration".into())
}

pub(super) fn valid_digest(digest: &str) -> bool {
    digest.strip_prefix("sha256:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

fn validate_path(path: &str, tag: &str) -> Result<()> {
    if tag.contains(':') {
        return Err(AppError::Validation("A destination tag is required".into()));
    }
    Image {
        image: path.to_owned(),
        reference: tag.to_owned(),
        scope: Scope::default(),
        scheduler_cluster_ids: vec![],
    }
    .manifest("")?;
    Ok(())
}

impl Target {
    pub(super) fn destination(&self, source: &str, tag: &str) -> Result<String> {
        let (repo, name) = source
            .split_once('/')
            .ok_or_else(|| AppError::Validation("Use repository/image".into()))?;
        if repo != self.repository {
            return Err(AppError::Validation(
                "This target does not accept that source repository".into(),
            ));
        }
        let path = format!("{}/{}", self.namespace, name);
        validate_path(&path, tag)?;
        Ok(format!("{}/{path}", self.registry))
    }
}

pub(super) fn parse_targets(json: &str) -> Result<Vec<Target>> {
    let mut list: Vec<Target> = serde_json::from_str(json).map_err(|_| invalid_config())?;
    let mut ids = HashSet::new();
    for target in &mut list {
        if target.id.is_empty()
            || target.id.len() > 40
            || !target
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            || !ids.insert(target.id.clone())
            || target.repository.contains('/')
            || target
                .username
                .as_deref()
                .is_some_and(|s| s.trim().is_empty() || s.contains(':'))
        {
            return Err(invalid_config());
        }
        validate_path(&target.repository, "test").map_err(|_| invalid_config())?;
        validate_path(&target.namespace, "test").map_err(|_| invalid_config())?;
        target.registry = origin(&target.registry).map_err(|_| invalid_config())?;
        target.token_origin = target
            .token_origin
            .as_deref()
            .map(origin)
            .transpose()
            .map_err(|_| invalid_config())?;
    }
    Ok(list)
}

pub(super) fn targets() -> Result<Vec<Target>> {
    parse_targets(&std::env::var("ARSENAL_OCI_PUSH_TARGETS").unwrap_or_else(|_| "[]".into()))
}

pub(super) fn target(id: &str) -> Result<Target> {
    targets()?
        .into_iter()
        .find(|t| t.id == id)
        .ok_or_else(|| AppError::Validation("Unknown registry target".into()))
}

pub(super) fn check_destination(info: &Detail) -> Result<Target> {
    let target = target(&info.target)?;
    info.image.manifest("")?;
    if (info.automatic && !target.on_push)
        || !valid_digest(&info.digest)
        || target.destination(&info.image.image, &info.tag)? != info.destination
    {
        return Err(AppError::Conflict(
            "Distribution target changed, create a new job".into(),
        ));
    }
    Ok(target)
}

struct Registry {
    base: String,
    path: String,
    user: Option<String>,
    secret: Option<String>,
    token_origin: Option<String>,
    token: Option<String>,
    client: Client,
}

impl Registry {
    fn new(
        base: String,
        path: String,
        user: Option<String>,
        secret_key: &str,
        token_origin: Option<String>,
    ) -> Transfer<Self> {
        let secret = secret_or_env(secret_key).map_err(|_| "Registry credential unavailable")?;
        if user.is_some() && secret.is_none() {
            return Err("Registry credential unavailable");
        }
        let client = internal_service_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| "Registry client unavailable")?;
        Ok(Self {
            base,
            path,
            user,
            secret,
            token_origin,
            token: None,
            client,
        })
    }

    fn url(&self, part: &str) -> String {
        format!("{}/v2/{}/{part}", self.base, self.path)
    }

    fn credentials(&self, req: RequestBuilder) -> RequestBuilder {
        match (&self.user, &self.secret) {
            (Some(user), Some(secret)) => req.basic_auth(user, Some(secret)),
            (None, Some(secret)) => req.bearer_auth(secret),
            _ => req,
        }
    }

    async fn challenge(&mut self, response: &Response, access: &str) -> Transfer<()> {
        let header = response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok())
            .ok_or("Registry rejected credentials")?;
        let params = ProxyService::parse_bearer_challenge(header);
        let mut realm = Url::parse(
            params
                .get("realm")
                .ok_or("Expected a registry bearer challenge")?,
        )
        .map_err(|_| "Invalid registry token endpoint")?;
        // Cross-origin login only with explicit operator approval. Credentials
        // never follow redirects, including those from token endpoints.
        let issuer = realm.origin().ascii_serialization();
        if (issuer != self.base && Some(&issuer) != self.token_origin.as_ref())
            || !realm.username().is_empty()
            || realm.password().is_some()
            || realm.fragment().is_some()
            || realm.query().is_some()
        {
            return Err("Unapproved registry token endpoint");
        }
        let scope = format!("repository:{}:{access}", self.path);
        realm.query_pairs_mut().append_pair("scope", &scope);
        if let Some(service) = params.get("service") {
            realm.query_pairs_mut().append_pair("service", service);
        }
        let response = self
            .credentials(self.client.get(realm))
            .send()
            .await
            .map_err(|_| "Token service unavailable")?;
        if !response.status().is_success() {
            return Err("Registry token denied");
        }
        let bytes = read_body_capped(response, 64 * 1024)
            .await
            .map_err(|_| "Invalid token response")?;
        #[derive(Deserialize)]
        struct Tokens {
            token: Option<String>,
            access_token: Option<String>,
        }
        let body: Tokens = serde_json::from_slice(&bytes).map_err(|_| "Invalid token response")?;
        self.token = Some(
            body.token
                .or(body.access_token)
                .filter(|v| !v.is_empty())
                .ok_or("Empty registry token")?,
        );
        Ok(())
    }

    async fn send(&mut self, req: RequestBuilder, access: &str) -> Transfer<Response> {
        let make = || req.try_clone().ok_or("Cannot retry registry request");
        let authenticated = if let Some(token) = &self.token {
            make()?.bearer_auth(token)
        } else {
            self.credentials(make()?)
        };
        let res = authenticated
            .send()
            .await
            .map_err(|_| "Registry unavailable")?;
        if res.status() != StatusCode::UNAUTHORIZED {
            return Ok(res);
        }
        self.challenge(&res, access).await?;
        req.bearer_auth(self.token.as_ref().ok_or("Missing registry token")?)
            .send()
            .await
            .map_err(|_| "Registry unavailable")
    }

    async fn manifest(
        &mut self,
        reference: &str,
        digest: &str,
        access: &str,
    ) -> Transfer<(Vec<u8>, String)> {
        let req = self
            .client
            .get(self.url(&format!("manifests/{reference}")))
            .header(header::ACCEPT, ACCEPT);
        let response = self.send(req, access).await?;
        if response.status() != StatusCode::OK {
            return Err("Manifest read failed");
        }
        let mime = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|s| s.to_str().ok())
            .and_then(|m| m.split(';').next())
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !ACCEPT.split(", ").any(|t| t == mime) {
            return Err("Unsupported manifest type");
        }
        let bytes = read_body_capped(response, MANIFEST_LIMIT)
            .await
            .map_err(|_| "Invalid manifest response")?;
        if format!("sha256:{:x}", Sha256::digest(&bytes)) != digest {
            return Err("Manifest digest mismatch");
        }
        Ok((bytes, mime))
    }

    async fn has_blob(&mut self, blob: &Descriptor) -> Transfer<bool> {
        let req = self
            .client
            .head(self.url(&format!("blobs/{}", blob.digest)));
        let response = self.send(req, "pull,push").await?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(false),
            StatusCode::OK => {
                let headers = response.headers();
                if headers
                    .get("docker-content-digest")
                    .is_some_and(|v| v.as_bytes() != blob.digest.as_bytes())
                    || headers.get(header::CONTENT_LENGTH).is_some_and(|v| {
                        v.to_str().ok().and_then(|s| s.parse::<u64>().ok()) != Some(blob.size)
                    })
                {
                    return Err("Destination blob mismatch");
                }
                Ok(true)
            }
            _ => Err("Destination blob check failed"),
        }
    }

    fn upload_url(&self, response: &Response, digest: &str) -> Transfer<Url> {
        let location = response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or("Missing upload location")?;
        let mut url = response
            .url()
            .join(location)
            .map_err(|_| "Invalid upload location")?;
        if url.origin().ascii_serialization() != self.base
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || !url
                .path()
                .starts_with(&format!("/v2/{}/blobs/uploads/", self.path))
            || url.query_pairs().any(|(k, _)| k == "digest")
        {
            return Err("Unapproved registry upload location");
        }
        url.query_pairs_mut().append_pair("digest", digest);
        Ok(url)
    }

    async fn blob(&mut self, src: &mut Registry, blob: &Descriptor) -> Transfer<()> {
        if self.has_blob(blob).await? {
            return Ok(());
        }
        let get = src.client.get(src.url(&format!("blobs/{}", blob.digest)));
        let mut data = src.send(get, "pull").await?;
        if data.status().is_redirection() {
            let approved = std::env::var("ARSENAL_OCI_BLOB_ORIGIN")
                .ok()
                .and_then(|v| origin(&v).ok());
            let url = data
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| Url::parse(s).ok())
                .ok_or("Source blob redirection denied")?;
            if !url.username().is_empty()
                || url.password().is_some()
                || Some(url.origin().ascii_serialization()) != approved
            {
                return Err("Unapproved source blob origin");
            }
            // Signed object URLs never receive the source or destination token.
            data = src
                .client
                .get(url)
                .send()
                .await
                .map_err(|_| "Source object unavailable")?;
        }
        if data.status() != StatusCode::OK || data.content_length().is_some_and(|n| n != blob.size)
        {
            return Err("Source blob unavailable or truncated");
        }
        let req = self
            .client
            .post(self.url("blobs/uploads/"))
            .header(header::CONTENT_LENGTH, "0");
        let response = self.send(req, "pull,push").await?;
        if response.status() != StatusCode::ACCEPTED {
            return Err("Blob upload initiation failed");
        }
        let url = self.upload_url(&response, &blob.digest)?;
        // Stream directly. The receiving registry validates the digest before
        // commit. A failed PUT is retried by starting again from the HEAD check.
        let request = self
            .client
            .request(Method::PUT, url)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_LENGTH, blob.size)
            .body(reqwest::Body::wrap_stream(data.bytes_stream()));
        let request = if let Some(token) = &self.token {
            request.bearer_auth(token)
        } else {
            self.credentials(request)
        };
        let response = request
            .send()
            .await
            .map_err(|_| "Blob upload interrupted")?;
        if response.status() != StatusCode::CREATED || !self.has_blob(blob).await? {
            return Err("Blob commit verification failed");
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Descriptor {
    digest: String,
    size: u64,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(rename = "schemaVersion")]
    version: u8,
    manifests: Option<Vec<Descriptor>>,
    config: Option<Descriptor>,
    layers: Option<Vec<Descriptor>>,
}

/// Iterative postorder traversal. Verify every source manifest by digest,
/// publish complete children before the index, and write the tag last.
async fn deliver(
    source: &mut Registry,
    dest: &mut Registry,
    digest: &str,
    tag: &str,
) -> Transfer<()> {
    enum Step {
        Manifest(String, usize),
        Blob(Descriptor),
        Publish(String, String, Vec<u8>),
    }
    let mut seen = HashSet::new();
    let mut tasks = vec![Step::Manifest(digest.to_owned(), 0)];
    while let Some(step) = tasks.pop() {
        if seen.len() + tasks.len() > 16384 {
            return Err("Image has too many objects");
        }
        match step {
            Step::Manifest(id, depth) => {
                if depth > 8 || !valid_digest(&id) {
                    return Err("Unsupported image index");
                }
                if !seen.insert(id.clone()) {
                    continue;
                }
                let (bytes, mime) = source.manifest(&id, &id, "pull").await?;
                let manifest: Manifest =
                    serde_json::from_slice(&bytes).map_err(|_| "Invalid OCI manifest")?;
                if manifest.version != 2 {
                    return Err("Unsupported manifest schema");
                }
                tasks.push(Step::Publish(id, mime, bytes));
                match (manifest.manifests, manifest.config, manifest.layers) {
                    (Some(children), None, None) if !children.is_empty() => {
                        for child in children {
                            tasks.push(Step::Manifest(child.digest, depth + 1));
                        }
                    }
                    (None, Some(config), Some(layers)) => {
                        tasks.extend(layers.into_iter().map(Step::Blob));
                        tasks.push(Step::Blob(config));
                    }
                    _ => return Err("Incomplete OCI manifest"),
                }
            }
            Step::Blob(blob) => {
                if !valid_digest(&blob.digest) {
                    return Err("Unsupported blob digest");
                }
                if seen.insert(blob.digest.clone()) {
                    dest.blob(source, &blob).await?;
                }
            }
            Step::Publish(id, mime, bytes) => {
                let reference = if id == digest { tag } else { id.as_str() };
                let req = dest
                    .client
                    .put(dest.url(&format!("manifests/{reference}")))
                    .header(header::CONTENT_TYPE, mime)
                    .body(bytes);
                let response = dest.send(req, "pull,push").await?;
                if response.status() != StatusCode::CREATED {
                    return Err("Manifest publication failed");
                }
                dest.manifest(reference, &id, "pull,push").await?;
            }
        }
    }
    Ok(())
}

pub(super) async fn copy(info: &Detail) -> Transfer<()> {
    let target =
        check_destination(info).map_err(|_| "Registry destination unavailable or changed")?;
    let source = std::env::var("ARSENAL_OCI_SOURCE_URL")
        .ok()
        .and_then(|v| origin(&v).ok())
        .ok_or("Arsenal registry unavailable")?;
    let path = info
        .destination
        .strip_prefix(&format!("{}/", target.registry))
        .ok_or("Destination mismatch")?;
    // A namespace rewrite can send a publication back through the same
    // on-push rule, growing the path on every iteration.
    if source == target.registry {
        return Err("Source and destination must be different registries");
    }
    let mut src = Registry::new(
        source,
        info.image.image.clone(),
        std::env::var("ARSENAL_OCI_SOURCE_USER").ok(),
        "ARSENAL_OCI_SOURCE_SECRET",
        None,
    )?;
    let mut dst = Registry::new(
        target.registry,
        path.to_owned(),
        target.username,
        &format!(
            "ARSENAL_OCI_TARGET_{}_SECRET",
            target.id.to_ascii_uppercase()
        ),
        target.token_origin,
    )?;
    tokio::time::timeout(
        Duration::from_secs(3600),
        deliver(&mut src, &mut dst, &info.digest, &info.tag),
    )
    .await
    .map_err(|_| "Registry transfer timed out")?
}

#[cfg(ak_test_shard = "handlers-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::{
        matchers::{body_bytes, header, method, path, query_param},
        Mock, MockServer, ResponseTemplate,
    };

    fn endpoint(server: &MockServer) -> Registry {
        Registry {
            base: server.uri(),
            path: "team/app".into(),
            user: None,
            secret: None,
            token_origin: None,
            token: None,
            client: internal_service_client_builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        }
    }

    fn digest(bytes: &[u8]) -> String {
        format!("sha256:{:x}", Sha256::digest(bytes))
    }

    #[test]
    fn restricts_namespaces_and_does_not_expose_credentials() {
        let config = json!([{"id":"prod", "registry":"https://harbor.example.net", "repository":"docker-hosted", "namespace":"project", "username":"robot"}]);
        let target = parse_targets(&config.to_string()).unwrap().remove(0);
        assert_eq!(
            target
                .destination("docker-hosted/frontend/app", "release")
                .unwrap(),
            "https://harbor.example.net/project/frontend/app"
        );
        assert!(!serde_json::to_string(&target).unwrap().contains("robot"));
        assert!(target.destination("another/frontend", "v1").is_err());
        assert!(target.destination("docker-hosted/../../app", "v1").is_err());
        assert!(target
            .destination("docker-hosted/app", "tag/other")
            .is_err());
        for url in [
            "http://out.example.net",
            "https://user@out.example.net",
            "https://out.example.net/other",
        ] {
            let mut bad = config.clone();
            bad[0]["registry"] = json!(url);
            assert!(parse_targets(&bad.to_string()).is_err());
        }
        let mut bad = config.clone();
        bad[0]["password"] = json!("not accepted");
        assert!(parse_targets(&bad.to_string()).is_err());
    }

    #[tokio::test]
    async fn uses_scoped_token_only_at_the_registry() {
        let server = MockServer::start().await;
        let mut reg = endpoint(&server);
        let auth = format!(
            "Bearer realm=\"{}/token\",service=\"registry\"",
            server.uri()
        );
        Mock::given(method("HEAD"))
            .and(path("/v2/team/app/blobs/hash"))
            .respond_with(
                ResponseTemplate::new(401).insert_header("www-authenticate", auth.as_str()),
            )
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/token"))
            .and(query_param("service", "registry"))
            .and(query_param("scope", "repository:team/app:pull,push"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"access_token":"fixture"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("HEAD"))
            .and(path("/v2/team/app/blobs/hash"))
            .and(header("authorization", "Bearer fixture"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        assert!(!reg
            .has_blob(&Descriptor {
                digest: "hash".into(),
                size: 3
            })
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn rejects_external_auth_and_upload_locations() {
        let server = MockServer::start().await;
        let mut reg = endpoint(&server);
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(401).insert_header(
                "www-authenticate",
                "Bearer realm=\"https://other.invalid/token\"",
            ))
            .mount(&server)
            .await;
        let req = reg.client.head(reg.url("blobs/hash"));
        let error = reg.send(req, "pull,push").await.unwrap_err();
        assert_eq!(error, "Unapproved registry token endpoint");
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(202).insert_header(
                "location",
                "https://other.invalid/v2/team/app/blobs/uploads/id",
            ))
            .mount(&server)
            .await;
        let res = reg
            .client
            .post(reg.url("blobs/uploads/"))
            .send()
            .await
            .unwrap();
        assert!(reg.upload_url(&res, "sha256:test").is_err());
    }

    #[tokio::test]
    async fn verifies_child_and_blob_before_publishing_an_index() {
        let src = MockServer::start().await;
        let dst = MockServer::start().await;
        let blob = b"fixture layer";
        let cfg = b"{}";
        let desc = |body: &[u8]| json!({"size":body.len(),"digest":digest(body)});
        let child = json!({"schemaVersion":2,"config":desc(cfg),"layers":[desc(blob)]}).to_string();
        let top =
            json!({"schemaVersion":2,"manifests":[desc(child.as_bytes()),desc(child.as_bytes())]})
                .to_string();
        for (refname, media, body) in [
            (
                digest(child.as_bytes()),
                "application/vnd.oci.image.manifest.v1+json",
                child.as_str(),
            ),
            (
                "release".into(),
                "application/vnd.oci.image.index.v1+json",
                top.as_str(),
            ),
        ] {
            let get = ResponseTemplate::new(200).set_body_raw(body.as_bytes().to_vec(), media);
            Mock::given(method("GET"))
                .and(path(format!(
                    "/v2/team/app/manifests/{}",
                    digest(body.as_bytes())
                )))
                .respond_with(get.clone())
                .expect(1)
                .mount(&src)
                .await;
            let name = format!("/v2/team/app/manifests/{refname}");
            Mock::given(method("PUT"))
                .and(path(name.clone()))
                .and(body_bytes(body.as_bytes().to_vec()))
                .respond_with(ResponseTemplate::new(201))
                .expect(1)
                .mount(&dst)
                .await;
            Mock::given(method("GET"))
                .and(path(name))
                .respond_with(get)
                .expect(1)
                .mount(&dst)
                .await;
        }
        let layer_url = format!("/v2/team/app/blobs/{}", digest(blob));
        Mock::given(method("HEAD"))
            .and(path(format!("/v2/team/app/blobs/{}", digest(cfg))))
            .respond_with(ResponseTemplate::new(200).insert_header("content-length", "2"))
            .expect(1)
            .mount(&dst)
            .await;
        Mock::given(method("HEAD"))
            .and(path(layer_url.clone()))
            .respond_with(ResponseTemplate::new(404))
            .up_to_n_times(1)
            .expect(1)
            .mount(&dst)
            .await;
        Mock::given(method("GET"))
            .and(path(layer_url.clone()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(blob.to_vec()))
            .expect(1)
            .mount(&src)
            .await;
        Mock::given(method("POST"))
            .and(path("/v2/team/app/blobs/uploads/"))
            .respond_with(
                ResponseTemplate::new(202)
                    .insert_header("location", "/v2/team/app/blobs/uploads/1?state=kept"),
            )
            .expect(1)
            .mount(&dst)
            .await;
        Mock::given(method("PUT"))
            .and(path("/v2/team/app/blobs/uploads/1"))
            .and(body_bytes(blob.to_vec()))
            .and(query_param("state", "kept"))
            .and(query_param("digest", digest(blob)))
            .respond_with(ResponseTemplate::new(201))
            .expect(1)
            .mount(&dst)
            .await;
        Mock::given(method("HEAD"))
            .and(path(layer_url))
            .respond_with(ResponseTemplate::new(200).insert_header("content-length", "13"))
            .expect(1)
            .mount(&dst)
            .await;
        deliver(
            &mut endpoint(&src),
            &mut endpoint(&dst),
            &digest(top.as_bytes()),
            "release",
        )
        .await
        .unwrap();
        let requests = dst.received_requests().await.unwrap();
        let writes: Vec<_> = requests
            .iter()
            .filter(|r| r.method.as_str() == "PUT")
            .map(|r| r.url.path())
            .collect();
        assert_eq!(writes.len(), 3);
        assert!(writes[0].ends_with("uploads/1"));
        assert!(writes[1].ends_with(&digest(child.as_bytes())));
        assert!(writes[2].ends_with("manifests/release"));
    }

    #[tokio::test]
    async fn source_digest_mismatch_never_touches_target() {
        let src = MockServer::start().await;
        let dst = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw("changed", "application/vnd.oci.image.index.v1+json"),
            )
            .mount(&src)
            .await;
        assert_eq!(
            deliver(
                &mut endpoint(&src),
                &mut endpoint(&dst),
                &digest(b"original"),
                "release"
            )
            .await
            .unwrap_err(),
            "Manifest digest mismatch"
        );
        assert!(dst.received_requests().await.unwrap().is_empty());
    }
}
