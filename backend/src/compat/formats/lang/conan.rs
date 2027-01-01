//! Conan (plan L10): the Artifactory surface of `$AF/api/conan/<key>/...`
//! over the native `handlers::conan` v2 API.
//!
//! - `v1/users/authenticate` and `v1/users/check_credentials` are the native
//!   v2 ones ([`native_rest`]).
//! - `v1/conans/<ref>[/packages/<pid>]/download_urls` and `.../digest` map
//!   the files of the latest revision onto `v1/files/<layout>` URLs,
//!   built from the native listings with the caller's credentials
//!   ([`serve`]). `v1/files/...` reads the native v2 file routes.
//! - Artifactory keeps a `.timestamp` file in each recipe revision folder
//!   (`<user>/<name>/<version>/<channel>/<rrev>/`) and package revision
//!   folder (`.../<rrev>/package/<pid>/<prev>/`). It is written as a
//!   generated file when the native handler accepts the revision's
//!   `conanmanifest.txt` (the upload that publishes it), and pruned when a
//!   recipe, revision or package is removed ([`after_forward`]).
//!
//! A plain-PUT recipe file is a plain file: the native search reads the
//! Conan metadata of API uploads only.

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use serde_json::{Map, Value};
use tower::ServiceExt;

use crate::api::SharedState;
use crate::compat::content;
use crate::compat::error::ArtifactoryError;
use crate::compat::formats::hooks;
use crate::compat::formats::index::store;
use crate::compat::formats::selfupstream;
use crate::compat::formats::urls::Bases;

use super::{body_text, sub_request};

/// The manifest whose upload publishes a recipe or package revision.
const MANIFEST: &str = "conanmanifest.txt";

/// A recipe reference `<name>/<version>@<user>/<channel>` (decoded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub name: String,
    pub version: String,
    pub user: String,
    pub channel: String,
}

impl Ref {
    fn of(name: &str, version: &str, user: &str, channel: &str) -> Self {
        Self {
            name: decode(name),
            version: decode(version),
            user: decode(user),
            channel: decode(channel),
        }
    }

    /// The native v2 recipe URL below the key.
    fn v2(&self) -> String {
        format!(
            "v2/conans/{}/{}/{}/{}",
            enc(&self.name),
            enc(&self.version),
            enc(&self.user),
            enc(&self.channel)
        )
    }

    /// Artifactory's storage folder of the recipe.
    fn layout(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.user, self.name, self.version, self.channel
        )
    }
}

fn decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

/// The native path (below the key) of an Artifactory-only Conan URL:
/// v1 user endpoints and `v1/files/...` downloads. `None` keeps `rest`.
pub fn native_rest(rest: &str) -> Option<String> {
    if let Some(r) = rest.strip_prefix("v1/users/") {
        return Some(format!("v2/users/{r}"));
    }
    let parts: Vec<&str> = rest.strip_prefix("v1/files/")?.splitn(9, '/').collect();
    match parts.as_slice() {
        [u, n, v, c, rr, "export", file @ ..] if !file.is_empty() => Some(format!(
            "{}/revisions/{rr}/files/{}",
            Ref::of(n, v, u, c).v2(),
            file.join("/")
        )),
        [u, n, v, c, rr, "package", pid, pr, file] => Some(format!(
            "{}/revisions/{rr}/packages/{pid}/revisions/{pr}/files/{file}",
            Ref::of(n, v, u, c).v2()
        )),
        _ => None,
    }
}

/// A v1 `download_urls` / `digest` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Urls {
    pub recipe: Ref,
    /// The package id for a binary package's URLs.
    pub package: Option<String>,
    /// `digest`: the manifest only.
    pub digest: bool,
}

/// The v1 URL request of `rest`, `None` for anything else.
pub fn parse_urls(rest: &str) -> Option<Urls> {
    let parts: Vec<&str> = rest.strip_prefix("v1/conans/")?.split('/').collect();
    let (n, v, u, c, package, last) = match parts.as_slice() {
        [n, v, u, c, last] => (n, v, u, c, None, *last),
        [n, v, u, c, "packages", pid, last] => (n, v, u, c, Some(decode(pid)), *last),
        _ => return None,
    };
    let digest = match last {
        "download_urls" => false,
        "digest" => true,
        _ => return None,
    };
    Some(Urls {
        recipe: Ref::of(n, v, u, c),
        package,
        digest,
    })
}

/// `{file: url}` for `files` below `base` (a `v1/files/...` folder URL).
pub fn url_map(base: &str, files: &[String], digest: bool) -> Map<String, Value> {
    files
        .iter()
        .filter(|f| !digest || f.as_str() == MANIFEST)
        .map(|f| (f.clone(), Value::String(format!("{base}/{f}"))))
        .collect()
}

/// A change the native handler made that touches the `.timestamp` files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A revision was published: write the `.timestamp` at this path.
    Published(String),
    /// Revisions were removed: prune the generated files under this folder.
    Removed(String),
}

/// The change a successful `method rest` (native v2 URL space) makes.
pub fn change(method: &Method, rest: &str) -> Option<Change> {
    let parts: Vec<&str> = rest.strip_prefix("v2/conans/")?.split('/').collect();
    let (n, v, u, c, tail) = match parts.as_slice() {
        [n, v, u, c, tail @ ..] => (*n, *v, *u, *c, tail),
        _ => return None,
    };
    let base = Ref::of(n, v, u, c).layout();
    let d = decode;
    if *method == Method::PUT {
        return match tail {
            ["revisions", rr, "files", f] if *f == MANIFEST => {
                Some(Change::Published(format!("{base}/{}/.timestamp", d(rr))))
            }
            ["revisions", rr, "packages", pid, "revisions", pr, "files", f] if *f == MANIFEST => {
                Some(Change::Published(format!(
                    "{base}/{}/package/{}/{}/.timestamp",
                    d(rr),
                    d(pid),
                    d(pr)
                )))
            }
            _ => None,
        };
    }
    if *method != Method::DELETE {
        return None;
    }
    let folder = match tail {
        [] => format!("{base}/"),
        ["revisions", rr] => format!("{base}/{}/", d(rr)),
        ["revisions", rr, "packages"] => format!("{base}/{}/package/", d(rr)),
        ["revisions", rr, "packages", pid, "revisions", pr] => {
            format!("{base}/{}/package/{}/{}/", d(rr), d(pid), d(pr))
        }
        _ => return None,
    };
    Some(Change::Removed(folder))
}

/// Serve the API root (login check), the v1 protocol, the raw-file
/// fallback and `v1/conans/.../download_urls|digest`; `Err` hands the
/// request on.
pub async fn serve(
    state: &SharedState,
    native: &Router,
    key: &str,
    rest: &str,
    request: Request,
) -> Result<Response, Box<Request>> {
    let method = request.method().clone();
    let read = matches!(method, Method::GET | Method::HEAD);
    let own = |r: &hooks::FmtRepo| r.package_type == "conan";
    let root = rest.trim_matches('/').is_empty();
    let raw = read && !root && !rest.starts_with("v1/") && !rest.starts_with("v2/");
    let v1 = parse_v1(&method, rest);
    if (root && read) || raw || v1.is_some() {
        if !hooks::repo(state, key).await.is_some_and(|r| own(&r)) {
            return Err(Box::new(request));
        }
        if root {
            return Ok(super::login_check(request.headers(), key).await);
        }
        if let Some(call) = v1 {
            return Ok(serve_v1(state, native, key, call, request).await);
        }
        if !super::safe_rest(rest) {
            return Ok(ArtifactoryError::bad_request("Invalid path").into_response());
        }
        return Ok(raw_file(key, rest, request).await);
    }
    if method != Method::GET {
        return Err(Box::new(request));
    }
    let Some(urls) = parse_urls(rest) else {
        return Err(Box::new(request));
    };
    let ctx = Ctx {
        native,
        headers: request.headers(),
        key,
    };
    let bases = Bases::of_request(request.headers(), request.uri());
    Ok(ctx.urls(&urls, &bases).await.unwrap_or_else(|r| r))
}

struct Ctx<'a> {
    native: &'a Router,
    headers: &'a HeaderMap,
    key: &'a str,
}

impl Ctx<'_> {
    /// The JSON of native `GET /conan/<key>/<rest>`; a refusal is translated.
    async fn json(&self, rest: &str) -> Result<Value, Response> {
        let uri = format!("/conan/{}/{rest}", self.key);
        let request = sub_request(self.headers, &Method::GET, &uri)
            .ok_or_else(|| ArtifactoryError::bad_request("Invalid reference").into_response())?;
        let resp = match self.native.clone().oneshot(request).await {
            Ok(r) => r,
            Err(never) => match never {},
        };
        if !resp.status().is_success() {
            return Err(content::translate(&Method::GET, resp).await);
        }
        serde_json::from_str(&body_text(resp).await)
            .map_err(|_| ArtifactoryError::not_found("Not Found").into_response())
    }

    async fn latest(&self, rest: &str) -> Result<String, Response> {
        self.json(&format!("{rest}/latest")).await?["revision"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| ArtifactoryError::not_found("Not Found").into_response())
    }

    async fn files(&self, rest: &str) -> Result<Vec<String>, Response> {
        let listing = self.json(&format!("{rest}/files")).await?;
        Ok(listing["files"]
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default())
    }

    async fn urls(&self, urls: &Urls, bases: &Bases) -> Result<Response, Response> {
        let recipe = urls.recipe.v2();
        let rr = self.latest(&recipe).await?;
        let (native_rev, folder) = match &urls.package {
            None => (
                format!("{recipe}/revisions/{rr}"),
                format!("{}/{rr}/export", urls.recipe.layout()),
            ),
            Some(pid) => {
                let pkg = format!("{recipe}/revisions/{rr}/packages/{}", enc(pid));
                let pr = self.latest(&pkg).await?;
                (
                    format!("{pkg}/revisions/{pr}"),
                    format!("{}/{rr}/package/{pid}/{pr}", urls.recipe.layout()),
                )
            }
        };
        let files = self.files(&native_rev).await?;
        let base = format!("{}/api/conan/{}/v1/files/{folder}", bases.af, self.key);
        Ok(axum::Json(url_map(&base, &files, urls.digest)).into_response())
    }
}

/// After the native handler answered `method rest` (native URL space) on
/// `key`: keep the `.timestamp` files in step. The response is unchanged.
pub async fn after_forward(
    state: &SharedState,
    key: &str,
    method: &Method,
    rest: &str,
    response: Response,
) -> Response {
    if *method == Method::DELETE && response.status() == StatusCode::NOT_FOUND {
        return empty_packages_delete(state, key, rest, response).await;
    }
    if !response.status().is_success() {
        return response;
    }
    let native = native_rest(rest);
    let rest = native.as_deref().unwrap_or(rest);
    if *method == Method::GET {
        return with_package_reference(rest, response).await;
    }
    let Some(change) = change(method, rest) else {
        return response;
    };
    let result = match change {
        Change::Published(path) => {
            let stamp = chrono::Utc::now().timestamp_millis().to_string();
            store::write(state, key, &path, Bytes::from(stamp), "text/plain").await
        }
        Change::Removed(folder) => match hooks::repo(state, key).await {
            Some(repo) => store::prune(state, key, repo.id, &folder, &[]).await,
            None => Ok(()),
        },
    };
    if let Err(e) = result {
        tracing::warn!("conan .timestamp upkeep in {key}: {e}");
    }
    response
}

/// `(recipe, recipe revision)` of a `DELETE v2/conans/<ref>/revisions/<rr>/packages`.
pub fn packages_delete(rest: &str) -> Option<(Ref, String)> {
    let parts: Vec<&str> = rest.strip_prefix("v2/conans/")?.split('/').collect();
    match parts.as_slice() {
        [n, v, u, c, "revisions", rr, "packages"] => Some((Ref::of(n, v, u, c), decode(rr))),
        _ => None,
    }
}

/// The native "No binary packages found" of deleting every package of a
/// recipe revision that has none (left): the original answers `200` as
/// long as the recipe revision itself exists (LANG-050).
async fn empty_packages_delete(
    state: &SharedState,
    key: &str,
    rest: &str,
    response: Response,
) -> Response {
    let native = native_rest(rest);
    let Some((r, rr)) = packages_delete(native.as_deref().unwrap_or(rest)) else {
        return response;
    };
    let (status, headers) = (response.status(), response.headers().clone());
    let text = body_text(response).await;
    if text.contains("No binary packages found")
        && recipe_revision_exists(state, key, &r, &rr).await
    {
        return StatusCode::OK.into_response();
    }
    let mut original = (status, text).into_response();
    *original.headers_mut() = headers;
    original
}

/// Whether recipe revision `rr` of `r` has live files in `key`.
async fn recipe_revision_exists(state: &SharedState, key: &str, r: &Ref, rr: &str) -> bool {
    let Some(repo) = hooks::repo(state, key).await else {
        return false;
    };
    let prefix = native_artifact_path(r, rr, None, "");
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM artifacts WHERE repository_id = $1 \
         AND is_deleted = false AND starts_with(path, $2))",
    )
    .bind(repo.id)
    .bind(&prefix)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false)
}

// ---------------------------------------------------------- v1 protocol ----

/// The revision a v1 (pre-revisions) client uploads to.
pub const V1_REVISION: &str = "0";

/// A v1 call this module answers (LANG-049).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V1 {
    /// `POST <ref>[/packages/<pid>]/upload_urls`.
    UploadUrls(Ref, Option<String>),
    /// `GET <ref>[/packages/<pid>]`: file name → MD5.
    Digests(Ref, Option<String>),
    /// `POST <ref>[/packages/<pid>]/remove_files`.
    RemoveFiles(Ref, Option<String>),
    /// `GET v1/conans/search?q=`.
    Search,
    /// `GET <ref>/search`: the packages of the latest revision.
    PackageSearch(Ref),
    /// `DELETE <ref>`.
    Delete(Ref),
    /// `POST <ref>/packages/delete`.
    DeletePackages(Ref),
}

/// The v1 call `<method> <rest>` names, `None` for anything else.
pub fn parse_v1(method: &Method, rest: &str) -> Option<V1> {
    let parts: Vec<&str> = rest
        .strip_prefix("v1/conans/")?
        .trim_end_matches('/')
        .split('/')
        .collect();
    if parts == ["search"] {
        return (*method == Method::GET).then_some(V1::Search);
    }
    let (n, v, u, c, tail) = match parts.as_slice() {
        [n, v, u, c, tail @ ..] => (*n, *v, *u, *c, tail),
        _ => return None,
    };
    let r = Ref::of(n, v, u, c);
    let get = matches!(*method, Method::GET | Method::HEAD);
    let post = *method == Method::POST;
    match tail {
        [] if get => Some(V1::Digests(r, None)),
        [] if *method == Method::DELETE => Some(V1::Delete(r)),
        ["upload_urls"] if post => Some(V1::UploadUrls(r, None)),
        ["remove_files"] if post => Some(V1::RemoveFiles(r, None)),
        ["search"] if get => Some(V1::PackageSearch(r)),
        ["packages", "delete"] if post => Some(V1::DeletePackages(r)),
        ["packages", pid] if get => Some(V1::Digests(r, Some(decode(pid)))),
        ["packages", pid, "upload_urls"] if post => Some(V1::UploadUrls(r, Some(decode(pid)))),
        ["packages", pid, "remove_files"] if post => Some(V1::RemoveFiles(r, Some(decode(pid)))),
        _ => None,
    }
}

/// The `v1/files/` folder (below the key) a v1 client uploads `package`
/// (or the recipe) of `r` to: revision [`V1_REVISION`].
pub fn upload_folder(r: &Ref, package: Option<&str>) -> String {
    let rr = V1_REVISION;
    match package {
        None => format!("v1/files/{}/{rr}/export", r.layout()),
        Some(pid) => format!("v1/files/{}/{rr}/package/{pid}/{rr}", r.layout()),
    }
}

/// A v1 search result: `<name>/<version>@<user>/<channel>` (the native
/// search leaves out `@_/_`).
pub fn v1_reference(reference: &str) -> String {
    if reference.contains('@') {
        reference.to_string()
    } else {
        format!("{reference}@_/_")
    }
}

/// A package of a v1 package search, with the fields v1 clients read.
pub fn v1_package_info(info: &Value) -> Value {
    let mut info = match info {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    for (field, empty) in [
        ("settings", Value::Object(Map::new())),
        ("options", Value::Object(Map::new())),
        ("requires", Value::Array(vec![])),
    ] {
        if info.get(field).is_none_or(Value::is_null) {
            info.insert(field.to_string(), empty);
        }
    }
    Value::Object(info)
}

/// The native artifact path of a stored file (the rows the native listings
/// read).
fn native_artifact_path(r: &Ref, rr: &str, package: Option<(&str, &str)>, file: &str) -> String {
    let base = format!(
        "{}/{}/{}/{}/revisions/{rr}",
        r.name, r.version, r.user, r.channel
    );
    match package {
        None => format!("{base}/files/{file}"),
        Some((pid, pr)) => format!("{base}/packages/{pid}/revisions/{pr}/files/{file}"),
    }
}

/// A file name from a v1 request body: one path segment.
fn plain_file(f: &str) -> bool {
    !f.is_empty() && f != "." && f != ".." && !f.contains('/') && !f.contains('\\')
}

impl Ctx<'_> {
    /// Native `<method> /conan/<key>/<rest>` with the caller's credentials.
    async fn send(&self, method: &Method, rest: &str) -> Result<Response, Response> {
        let uri = format!("/conan/{}/{rest}", self.key);
        let request = sub_request(self.headers, method, &uri)
            .ok_or_else(|| ArtifactoryError::bad_request("Invalid reference").into_response())?;
        Ok(match self.native.clone().oneshot(request).await {
            Ok(r) => r,
            Err(never) => match never {},
        })
    }

    /// The latest recipe revision and, for a package, its latest revision.
    async fn revisions(
        &self,
        r: &Ref,
        package: Option<&str>,
    ) -> Result<(String, Option<String>), Response> {
        let recipe = r.v2();
        let rr = self.latest(&recipe).await?;
        let pr = match package {
            None => None,
            Some(pid) => Some(
                self.latest(&format!("{recipe}/revisions/{rr}/packages/{}", enc(pid)))
                    .await?,
            ),
        };
        Ok((rr, pr))
    }

    /// The native URL (below the key) of a revision's folder.
    fn revision_url(r: &Ref, rr: &str, package: Option<(&str, &str)>) -> String {
        match package {
            None => format!("{}/revisions/{rr}", r.v2()),
            Some((pid, pr)) => format!(
                "{}/revisions/{rr}/packages/{}/revisions/{pr}",
                r.v2(),
                enc(pid)
            ),
        }
    }

    /// The MD5 of a native file download, streamed.
    async fn md5(&self, rest: &str) -> Result<String, Response> {
        use futures::StreamExt;
        use md5::{Digest, Md5};
        let resp = self.send(&Method::GET, rest).await?;
        if !resp.status().is_success() {
            return Err(content::translate(&Method::GET, resp).await);
        }
        let mut hasher = Md5::new();
        let mut stream = resp.into_body().into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                    .into_response()
            })?;
            hasher.update(&chunk);
        }
        Ok(hex::encode(hasher.finalize()))
    }

    async fn digests(&self, r: &Ref, package: Option<&str>) -> Result<Response, Response> {
        let (rr, pr) = self.revisions(r, package).await?;
        let folder = Self::revision_url(r, &rr, package.zip(pr.as_deref()));
        let mut map = Map::new();
        for file in self.files(&folder).await? {
            let md5 = self.md5(&format!("{folder}/files/{}", enc(&file))).await?;
            map.insert(file, Value::String(md5));
        }
        Ok(axum::Json(Value::Object(map)).into_response())
    }

    async fn search(&self, query: Option<&str>) -> Result<Response, Response> {
        let rest = match query {
            Some(q) if !q.is_empty() => format!("v2/conans/search?{q}"),
            _ => "v2/conans/search".to_string(),
        };
        let found = self.json(&rest).await?;
        let results: Vec<Value> = found["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|r| Value::String(v1_reference(r)))
            .collect();
        Ok(axum::Json(serde_json::json!({ "results": results })).into_response())
    }

    async fn package_search(&self, r: &Ref) -> Result<Response, Response> {
        let (rr, _) = self.revisions(r, None).await?;
        let found = self
            .json(&format!("{}/revisions/{rr}/search", r.v2()))
            .await?;
        let packages: Map<String, Value> = found
            .as_object()
            .into_iter()
            .flatten()
            .map(|(pid, info)| (pid.clone(), v1_package_info(info)))
            .collect();
        Ok(axum::Json(Value::Object(packages)).into_response())
    }

    /// Delete the named files of the latest revision through the content
    /// API, with the caller's credentials.
    async fn remove_files(
        &self,
        r: &Ref,
        package: Option<&str>,
        files: &[String],
    ) -> Result<Response, Response> {
        let (rr, pr) = self.revisions(r, package).await?;
        for file in files.iter().filter(|f| plain_file(f)) {
            let path = native_artifact_path(r, &rr, package.zip(pr.as_deref()), file);
            let uri = super::content_uri(self.key, &path);
            let request = sub_request(self.headers, &Method::DELETE, &uri)
                .ok_or_else(|| ArtifactoryError::bad_request("Invalid file").into_response())?;
            let resp = selfupstream::oneshot(request)
                .await
                .unwrap_or_else(|| ArtifactoryError::not_found("Not Found").into_response());
            if !resp.status().is_success() && resp.status() != StatusCode::NOT_FOUND {
                return Err(content::translate(&Method::DELETE, resp).await);
            }
        }
        Ok(StatusCode::OK.into_response())
    }

    /// A native delete; the `.timestamp` upkeep follows it.
    async fn delete(&self, state: &SharedState, rest: &str) -> Result<(), Response> {
        let resp = self.send(&Method::DELETE, rest).await?;
        let resp = after_forward(state, self.key, &Method::DELETE, rest, resp).await;
        if resp.status().is_success() || resp.status() == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(content::translate(&Method::DELETE, resp).await)
        }
    }

    /// `packages/delete`: the named packages (every package when none is
    /// named) of every recipe revision.
    async fn delete_packages(
        &self,
        state: &SharedState,
        r: &Ref,
        ids: &[String],
    ) -> Result<Response, Response> {
        let listing = self.json(&format!("{}/revisions", r.v2())).await?;
        let revisions: Vec<String> = listing["revisions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["revision"].as_str().map(str::to_string))
            .collect();
        for rr in &revisions {
            if ids.is_empty() {
                self.delete(state, &format!("{}/revisions/{rr}/packages", r.v2()))
                    .await?;
                continue;
            }
            for pid in ids {
                let pkg = format!("{}/revisions/{rr}/packages/{}", r.v2(), enc(pid));
                let Ok(prevs) = self.json(&format!("{pkg}/revisions")).await else {
                    continue;
                };
                for pr in prevs["revisions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["revision"].as_str())
                {
                    self.delete(state, &format!("{pkg}/revisions/{}", enc(pr)))
                        .await?;
                }
            }
        }
        Ok(StatusCode::OK.into_response())
    }
}

/// The JSON body of a v1 POST.
async fn json_body(request: Request) -> Result<Value, Response> {
    let bytes = super::upload_bytes(request, None, 1 << 20).await?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| ArtifactoryError::bad_request("Invalid JSON body").into_response())
}

/// The string list `field` of a v1 POST body.
fn string_list(body: &Value, field: &str) -> Vec<String> {
    body[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Answer a v1 call.
async fn serve_v1(
    state: &SharedState,
    native: &Router,
    key: &str,
    call: V1,
    request: Request,
) -> Response {
    let headers = request.headers().clone();
    let bases = Bases::of_request(&headers, request.uri());
    let query = request.uri().query().map(str::to_string);
    let ctx = Ctx {
        native,
        headers: &headers,
        key,
    };
    let result = match call {
        V1::UploadUrls(r, package) => match json_body(request).await {
            Ok(body) => {
                let folder = upload_folder(&r, package.as_deref());
                let base = format!("{}/api/conan/{key}/{folder}", bases.af);
                let files: Vec<String> = body
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(f, _)| f.clone())
                    .filter(|f| plain_file(f))
                    .collect();
                Ok(axum::Json(url_map(&base, &files, false)).into_response())
            }
            Err(resp) => Err(resp),
        },
        V1::Digests(r, package) => ctx.digests(&r, package.as_deref()).await,
        V1::RemoveFiles(r, package) => match json_body(request).await {
            Ok(body) => {
                ctx.remove_files(&r, package.as_deref(), &string_list(&body, "files"))
                    .await
            }
            Err(resp) => Err(resp),
        },
        V1::Search => ctx.search(query.as_deref()).await,
        V1::PackageSearch(r) => ctx.package_search(&r).await,
        V1::Delete(r) => {
            // A missing recipe is a 404, not a silent success.
            match ctx.latest(&r.v2()).await {
                Ok(_) => ctx
                    .delete(state, &r.v2())
                    .await
                    .map(|()| StatusCode::OK.into_response()),
                Err(resp) => Err(resp),
            }
        }
        V1::DeletePackages(r) => match json_body(request).await {
            Ok(body) => {
                ctx.delete_packages(state, &r, &string_list(&body, "package_ids"))
                    .await
            }
            Err(resp) => Err(resp),
        },
    };
    result.unwrap_or_else(|r| r)
}

/// `GET <stored path>`: the raw file (the replication fallback, LANG-070);
/// a path that cannot be read answers `400`, a refusal is kept.
async fn raw_file(key: &str, rest: &str, request: Request) -> Response {
    let resp = super::stored(request, &format!("/artifactory/{key}/{rest}")).await;
    if resp.status().is_success()
        || matches!(
            resp.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_MODIFIED
        )
    {
        return resp;
    }
    let path = urlencoding::decode(rest)
        .map(|p| p.into_owned())
        .unwrap_or_else(|_| rest.to_string());
    ArtifactoryError::bad_request(format!(
        "Couldn't perform replication: {key}/{path} could not be downloaded"
    ))
    .into_response()
}

/// The `packageReference` of a package revision listing (Artifactory names
/// the package it lists), for the native `rest` of the listing.
pub fn package_reference(rest: &str) -> Option<String> {
    let parts: Vec<&str> = rest.strip_prefix("v2/conans/")?.split('/').collect();
    match parts.as_slice() {
        [n, v, u, c, "revisions", rr, "packages", pid, "revisions"] => Some(format!(
            "{}/{}@{}/{}#{}:{}",
            decode(n),
            decode(v),
            decode(u),
            decode(c),
            decode(rr),
            decode(pid)
        )),
        _ => None,
    }
}

/// Add the `packageReference` to a successful package revision listing.
async fn with_package_reference(rest: &str, response: Response) -> Response {
    let Some(reference) = package_reference(rest) else {
        return response;
    };
    let (mut parts, body) = response.into_parts();
    let text = body_text(Response::new(body)).await;
    let Ok(Value::Object(mut doc)) = serde_json::from_str::<Value>(&text) else {
        parts.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::from(text));
    };
    doc.entry("packageReference")
        .or_insert(Value::String(reference));
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(Value::Object(doc).to_string()))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {

    #[test]
    fn packages_delete_paths() {
        let (r, rr) =
            super::packages_delete("v2/conans/zlib/1.3/_/_/revisions/abc/packages").unwrap();
        assert_eq!(
            (r.name.as_str(), r.version.as_str(), rr.as_str()),
            ("zlib", "1.3", "abc")
        );
        assert!(super::packages_delete("v2/conans/zlib/1.3/_/_/revisions/abc").is_none());
        assert!(
            super::packages_delete("v2/conans/zlib/1.3/_/_/revisions/abc/packages/p").is_none()
        );
    }

    use super::*;

    #[test]
    fn v1_user_endpoints_are_the_native_v2_ones() {
        assert_eq!(
            native_rest("v1/users/authenticate").as_deref(),
            Some("v2/users/authenticate")
        );
        assert_eq!(
            native_rest("v1/users/check_credentials").as_deref(),
            Some("v2/users/check_credentials")
        );
        assert_eq!(native_rest("v1/ping"), None);
        assert_eq!(native_rest("v2/conans/search"), None);
    }

    #[test]
    fn v1_file_urls_read_the_native_v2_files() {
        assert_eq!(
            native_rest("v1/files/_/zlib/1.0/_/abc/export/conanfile.py").as_deref(),
            Some("v2/conans/zlib/1.0/_/_/revisions/abc/files/conanfile.py")
        );
        assert_eq!(
            native_rest("v1/files/u/zlib/1.0/c/abc/package/pid/prev/conan_package.tgz").as_deref(),
            Some("v2/conans/zlib/1.0/u/c/revisions/abc/packages/pid/revisions/prev/files/conan_package.tgz")
        );
        assert_eq!(native_rest("v1/files/_/zlib/1.0/_/abc/export"), None);
        assert_eq!(native_rest("v1/files/_/zlib/1.0/_/abc/other/x"), None);
        assert_eq!(native_rest("v1/files/_/zlib"), None);
    }

    #[test]
    fn url_requests() {
        let r = Ref::of("zlib", "1.0", "_", "_");
        assert_eq!(
            parse_urls("v1/conans/zlib/1.0/_/_/download_urls"),
            Some(Urls {
                recipe: r.clone(),
                package: None,
                digest: false
            })
        );
        assert_eq!(
            parse_urls("v1/conans/zlib/1.0/_/_/packages/p1/digest"),
            Some(Urls {
                recipe: r,
                package: Some("p1".into()),
                digest: true
            })
        );
        assert_eq!(parse_urls("v1/conans/zlib/1.0/_/_/other"), None);
        assert_eq!(parse_urls("v1/conans/zlib/1.0/_/_/packages/p1/x"), None);
        assert_eq!(parse_urls("v2/conans/zlib/1.0/_/_/digest"), None);
    }

    #[test]
    fn url_maps_list_every_file_or_the_manifest() {
        let files = vec!["conanfile.py".to_string(), MANIFEST.to_string()];
        let all = url_map("http://h/b", &files, false);
        assert_eq!(all["conanfile.py"], "http://h/b/conanfile.py");
        assert_eq!(all.len(), 2);
        let digest = url_map("http://h/b", &files, true);
        assert_eq!(digest.len(), 1);
        assert_eq!(digest[MANIFEST], "http://h/b/conanmanifest.txt");
    }

    #[test]
    fn manifest_uploads_publish_a_timestamp() {
        assert_eq!(
            change(
                &Method::PUT,
                "v2/conans/z/1.0/_/_/revisions/r1/files/conanmanifest.txt"
            ),
            Some(Change::Published("_/z/1.0/_/r1/.timestamp".into()))
        );
        assert_eq!(
            change(
                &Method::PUT,
                "v2/conans/z/1.0/u/c/revisions/r1/packages/p/revisions/p1/files/conanmanifest.txt"
            ),
            Some(Change::Published(
                "u/z/1.0/c/r1/package/p/p1/.timestamp".into()
            ))
        );
        assert_eq!(
            change(
                &Method::PUT,
                "v2/conans/z/1.0/_/_/revisions/r1/files/conanfile.py"
            ),
            None
        );
        assert_eq!(
            change(
                &Method::GET,
                "v2/conans/z/1.0/_/_/revisions/r1/files/conanmanifest.txt"
            ),
            None
        );
    }

    #[test]
    fn removals_prune_their_folder() {
        let removed = |rest| change(&Method::DELETE, rest);
        assert_eq!(
            removed("v2/conans/z/1.0/_/_"),
            Some(Change::Removed("_/z/1.0/_/".into()))
        );
        assert_eq!(
            removed("v2/conans/z/1.0/_/_/revisions/r1"),
            Some(Change::Removed("_/z/1.0/_/r1/".into()))
        );
        assert_eq!(
            removed("v2/conans/z/1.0/_/_/revisions/r1/packages"),
            Some(Change::Removed("_/z/1.0/_/r1/package/".into()))
        );
        assert_eq!(
            removed("v2/conans/z/1.0/_/_/revisions/r1/packages/p/revisions/p1"),
            Some(Change::Removed("_/z/1.0/_/r1/package/p/p1/".into()))
        );
        assert_eq!(removed("v2/conans/z/1.0/_/_/latest"), None);
        assert_eq!(removed("v2/conans/z"), None);
        assert_eq!(removed("v1/ping"), None);
    }

    #[test]
    fn references_decode_and_encode() {
        let r = Ref::of("a%2Bb", "1.0", "_", "_");
        assert_eq!(r.name, "a+b");
        assert_eq!(r.v2(), "v2/conans/a%2Bb/1.0/_/_");
        assert_eq!(r.layout(), "_/a+b/1.0/_");
    }
}
