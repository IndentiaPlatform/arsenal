//! Artifactory web-UI repository views (plan task 12.3; REQ-ACCESS-068..072,
//! 077 and 104): repository administration helpers, the native browser,
//! artifact info, repository data, Set-Me-Up, the artifact-count widget,
//! onboarding and the storage summary.
//!
//! Every list is built from the repositories the caller may read (the same
//! visibility the `/artifactory/api/repositories` list applies), so a UI view
//! never shows a repository its native API would hide.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use axum::{
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::{may_access_repo, readable_repos, CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::handlers::artifactory_base;
use crate::compat::repos::model::{PackageType, RClass, RepoView};
use crate::compat::repos::store;
use crate::error::AppError;

use super::af::{af_route, flat, NOT_SERVED};

type UiResult<T> = Result<T, ArtifactoryError>;

/// The most repositories one view lists.
const LIST_CAP: i64 = 100_000;

/// One bundled layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub name: &'static str,
    pub artifact_path_pattern: &'static str,
    pub distinctive_descriptor_path_pattern: bool,
    pub descriptor_path_pattern: &'static str,
    pub folder_integration_revision_reg_exp: &'static str,
    pub file_integration_revision_reg_exp: &'static str,
}

const fn layout(
    name: &'static str,
    artifact: &'static str,
    descriptor: Option<&'static str>,
    folder: &'static str,
    file: &'static str,
) -> Layout {
    let (distinctive, descriptor) = match descriptor {
        Some(d) => (true, d),
        None => (false, ""),
    };
    Layout {
        name,
        artifact_path_pattern: artifact,
        distinctive_descriptor_path_pattern: distinctive,
        descriptor_path_pattern: descriptor,
        folder_integration_revision_reg_exp: folder,
        file_integration_revision_reg_exp: file,
    }
}

const TIMESTAMP_14: &str = r"\d{14}";

/// The bundled layouts, in the original's listing order (REQ-INTEGRATIONS-029;
/// the tools wave's table).
pub const LAYOUTS: [Layout; 21] = [
    layout(
        "maven-2-default",
        "[orgPath]/[module]/[baseRev](-[folderItegRev])/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]",
        Some("[orgPath]/[module]/[baseRev](-[folderItegRev])/[module]-[baseRev](-[fileItegRev])(-[classifier]).pom"),
        "SNAPSHOT",
        "SNAPSHOT|(?:(?:[0-9]{8}.[0-9]{6})-(?:[0-9]+))",
    ),
    layout(
        "ivy-default",
        "[org]/[module]/[baseRev](-[folderItegRev])/[type]s/[module](-[classifier])-[baseRev](-[fileItegRev]).[ext]",
        Some("[org]/[module]/[baseRev](-[folderItegRev])/[type]s/ivy-[baseRev](-[fileItegRev]).xml"),
        TIMESTAMP_14,
        TIMESTAMP_14,
    ),
    layout(
        "gradle-default",
        "[org]/[module]/[baseRev](-[folderItegRev])/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]",
        Some("[org]/[module]/ivy-[baseRev](-[fileItegRev]).xml"),
        TIMESTAMP_14,
        TIMESTAMP_14,
    ),
    layout(
        "maven-1-default",
        "[org]/[type]s/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]",
        Some("[org]/[type]s/[module]-[baseRev](-[fileItegRev]).pom"),
        ".+",
        ".+",
    ),
    layout(
        "npm-default",
        "[orgPath]/[module]/[module]-[baseRev](-[fileItegRev]).tgz",
        None,
        ".*",
        ".*",
    ),
    layout(
        "bower-default",
        "[orgPath]/[module]/[module]-[baseRev](-[fileItegRev]).[ext]",
        None,
        ".*",
        ".*",
    ),
    layout(
        "vcs-default",
        "[orgPath]/[module]/[refs<tags|branches>]/[baseRev]/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]",
        None,
        ".*",
        "[a-zA-Z0-9]{40}",
    ),
    layout(
        "sbt-default",
        "[org]/[module]/(scala_[scalaVersion<.+>])/(sbt_[sbtVersion<.+>])/[baseRev]/[type]s/[module](-[classifier]).[ext]",
        Some("[org]/[module]/(scala_[scalaVersion<.+>])/(sbt_[sbtVersion<.+>])/[baseRev]/[type]s/ivy.xml"),
        TIMESTAMP_14,
        TIMESTAMP_14,
    ),
    layout(
        "simple-default",
        "[orgPath]/[module]/[module]-[baseRev].[ext]",
        None,
        ".*",
        ".*",
    ),
    layout(
        "nuget-default",
        "[orgPath]/[module]/[module].[baseRev](-[fileItegRev]).nupkg",
        None,
        ".*",
        ".*",
    ),
    layout(
        "composer-default",
        "[orgPath]/[module]/[module]-[baseRev](-[fileItegRev]).[ext]",
        None,
        ".*",
        ".*",
    ),
    layout(
        "conan-default",
        "[org]/[module]/[baseRev]/[channel<[^/]+>]/[folderItegRev]/(package/[package_id<[^/]+>]/[fileItegRev]/)?[remainder<(?:.+)>]",
        None,
        "[^/]+",
        "[^/]+",
    ),
    layout(
        "puppet-default",
        "[orgPath]/[module]/[orgPath]-[module]-[baseRev].tar.gz",
        None,
        ".*",
        ".*",
    ),
    layout(
        "go-default",
        "[orgPath]/[module]/@v/v[refs].zip",
        None,
        ".*",
        ".*",
    ),
    layout(
        "build-default",
        "[orgPath]/[module](-[fileItegRev]).[ext]",
        None,
        ".*",
        ".*",
    ),
    layout(
        "cargo-default",
        "crates/[module]/[module]-[baseRev].crate",
        None,
        ".*",
        ".*",
    ),
    layout(
        "swift-default",
        "[orgPath]/[module]/[baseRev]/[module]-[baseRev].[ext]",
        None,
        ".*",
        ".*",
    ),
    layout(
        "terraform-module-default",
        "[orgPath]/[module]/[refs<[^/]+>]/v[baseRev].[ext]",
        None,
        ".*",
        ".*",
    ),
    // tf wave (REQ-TF-101..103): names the jfrog/artifactory provider sends as
    // `repo_layout_ref`. Only the names are observed; the patterns are best effort.
    layout(
        "terraform-provider-default",
        "[orgPath]/[module]/[baseRev]/terraform-provider-[module]_[baseRev]_[os<[^_]+>]_[arch<[^.]+>].[ext]",
        None,
        ".*",
        ".*",
    ),
    layout(
        "ansible-default",
        "[orgPath]/[module]/[orgPath]-[module]-[baseRev].tar.gz",
        None,
        ".*",
        ".*",
    ),
    layout(
        "nix-default",
        "[orgPath]/[module]/[module]-[baseRev].[ext]",
        None,
        ".*",
        ".*",
    ),
];

/// A readable repository: its id (for permission checks) and its view.
struct Repo {
    id: uuid::Uuid,
    view: RepoView,
}

impl Repo {
    fn key(&self) -> &str {
        &self.view.key
    }

    /// `LOCAL`, `REMOTE`, `VIRTUAL` or `FEDERATED`.
    fn class(&self) -> String {
        self.view.rclass_name().to_ascii_uppercase()
    }

    fn layout(&self) -> &str {
        self.view
            .config
            .get("repoLayoutRef")
            .and_then(Value::as_str)
            .unwrap_or_else(|| self.view.package_type.default_layout())
    }
}

fn db(e: AppError) -> ArtifactoryError {
    e.into()
}

/// The repositories `user` may read, internal (`~`) ones left out.
async fn readable(state: &SharedState, user: &AuthExtension) -> UiResult<Vec<Repo>> {
    let repos: Vec<_> = readable_repos(state, Some(user), LIST_CAP)
        .await
        .map_err(db)?
        .into_iter()
        .filter(|r| !r.key.starts_with('~'))
        .collect();
    let ids: HashMap<String, uuid::Uuid> = repos.iter().map(|r| (r.key.clone(), r.id)).collect();
    let views = store::load_views(&state.db, &repos).await.map_err(db)?;
    Ok(views
        .into_iter()
        .filter_map(|view| ids.get(&view.key).map(|&id| Repo { id, view }))
        .collect())
}

fn find<'a>(repos: &'a [Repo], key: &str) -> Option<&'a Repo> {
    repos.iter().find(|r| r.key() == key)
}

fn keys_where(repos: &[Repo], keep: impl Fn(&Repo) -> bool) -> Vec<String> {
    repos
        .iter()
        .filter(|r| keep(r))
        .map(|r| r.key().to_string())
        .collect()
}

fn of_type(pkg: &str) -> impl Fn(&Repo) -> bool + '_ {
    move |r| r.view.package_type.name.eq_ignore_ascii_case(pkg)
}

fn not_served() -> Response {
    ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, NOT_SERVED).into_response()
}

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    let views: [(&str, axum::routing::MethodRouter<SharedState>); 25] = [
        ("/admin/repositories/validatereponame", get(validate_name)),
        (
            "/admin/repositories/localavailablerepositories",
            get(local_keys),
        ),
        (
            "/admin/repositories/availablechoices",
            get(available_choices),
        ),
        ("/admin/repositories/getdockerstatus", get(docker_status)),
        ("/admin/repositories/remoteUrlMap", get(remote_url_map)),
        ("/admin/repolayouts", get(layouts)),
        ("/admin/repolayouts/{name}", get(layout_one)),
        ("/v1/native/repos/{type}", get(native_repos)),
        ("/nativeBrowser/{repo}", get(native_browser)),
        ("/v2/nativeBrowser/{repo}", get(native_browser)),
        (
            "/artifactgeneral/associatedVirtualRepos/{key}",
            get(associated_virtuals),
        ),
        ("/artifactgeneral/includedRepos/{key}", get(included_repos)),
        ("/repodata", get(repo_data)),
        ("/setMeUp", get(set_me_up)),
        ("/setMeUp/packageTypes", get(package_types)),
        ("/setMeUp/packages/{type}", get(set_me_up_packages)),
        ("/setMeUp/repositories/{key}", get(set_me_up_repository)),
        ("/setMeUp/nix/trustedPublicKey/{key}", get(repo_key_helper)),
        ("/setMeUp/publicKeyFilename/{key}", get(repo_key_helper)),
        ("/setMeUp/terraform/registry/{key}", get(terraform_registry)),
        ("/home/widget/artifactCount", get(artifact_count)),
        (
            "/onboarding/getReposListByPackageType/{type}",
            get(repos_by_type),
        ),
        ("/onboarding/getReposModel", get(repos_model)),
        ("/onboarding/initStatus", get(init_status)),
        ("/storagesummary", get(storage_summary)),
    ];
    views
        .into_iter()
        .fold(Router::new(), |r, (p, m)| af_route(r, p, m))
}

// --- ACCESS-068: repository administration --------------------------------

/// `validatereponame?repoKey=<k>`: `{"error"}` for an empty or taken key,
/// an empty `200` for a free one.
pub fn name_check(key: &str, taken: bool) -> Option<&'static str> {
    if key.trim().is_empty() {
        Some("Repository key cannot be empty")
    } else if taken {
        Some("Repository key already exists")
    } else {
        None
    }
}

async fn validate_name(
    State(state): State<SharedState>,
    _a: CompatAdmin,
    Query(q): Query<HashMap<String, String>>,
) -> UiResult<Response> {
    let key = q.get("repoKey").map(String::as_str).unwrap_or_default();
    let taken = !key.trim().is_empty()
        && store::existing_key_ci(&state.db, key)
            .await
            .map_err(db)?
            .is_some();
    Ok(match name_check(key, taken) {
        Some(m) => Json(json!({ "error": m })).into_response(),
        None => StatusCode::OK.into_response(),
    })
}

async fn local_keys(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
) -> UiResult<Json<Vec<String>>> {
    let repos = readable(&state, &u).await?;
    Ok(Json(keys_where(&repos, |r| r.view.rclass == RClass::Local)))
}

async fn available_choices(_a: CompatAdmin) -> Json<Value> {
    let layouts: Vec<&str> = LAYOUTS.iter().map(|l| l.name).collect();
    Json(json!({
        "repositoryLayouts": layouts,
        "keyPairs": [],
        "gpgKeyPairs": [],
        "ecdsaKeyPairs": [],
    }))
}

async fn docker_status(
    _a: CompatAdmin,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Json<Value> {
    let af = artifactory_base(&headers, &uri);
    let base = af.trim_end_matches("/artifactory").to_string();
    let hostname = base
        .split("://")
        .nth(1)
        .unwrap_or_default()
        .split('/')
        .next()
        .unwrap_or_default()
        .to_string();
    Json(json!({
        "hostname": hostname,
        "dockerPath": "REPO_PATH_PREFIX",
        "baseUrl": base,
        "skipDockerDns": true,
    }))
}

async fn remote_url_map(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
) -> UiResult<Json<BTreeMap<String, String>>> {
    let repos = readable(&state, &u).await?;
    Ok(Json(
        repos
            .iter()
            .filter(|r| r.view.rclass == RClass::Remote)
            .map(|r| (r.key().to_string(), r.view.public_url()))
            .collect(),
    ))
}

/// One layout document with the repositories that use it.
pub fn layout_doc(l: &Layout, users: &[(String, String)]) -> Value {
    let of = |class: &str| -> Vec<&str> {
        users
            .iter()
            .filter(|(_, c)| c == class)
            .map(|(k, _)| k.as_str())
            .collect()
    };
    json!({
        "name": l.name,
        "artifactPathPattern": l.artifact_path_pattern,
        "distinctiveDescriptorPathPattern": l.distinctive_descriptor_path_pattern,
        "descriptorPathPattern": l.descriptor_path_pattern,
        "folderIntegrationRevisionRegExp": l.folder_integration_revision_reg_exp,
        "fileIntegrationRevisionRegExp": l.file_integration_revision_reg_exp,
        "layoutActions": { "copy": true, "edit": false, "delete": false },
        "repositoryAssociations": {
            "localRepositories": of("LOCAL"),
            "remoteRepositories": of("REMOTE"),
            "virtualRepositories": of("VIRTUAL"),
        },
    })
}

fn users_of(repos: &[Repo], layout: &str) -> Vec<(String, String)> {
    repos
        .iter()
        .filter(|r| r.layout() == layout)
        .map(|r| (r.key().to_string(), r.class()))
        .collect()
}

async fn layouts(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
) -> UiResult<Json<Vec<Value>>> {
    let repos = readable(&state, &u).await?;
    Ok(Json(
        LAYOUTS
            .iter()
            .map(|l| layout_doc(l, &users_of(&repos, l.name)))
            .collect(),
    ))
}

async fn layout_one(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
    Path(name): Path<String>,
) -> UiResult<Json<Value>> {
    let Some(l) = LAYOUTS.iter().find(|l| l.name == name) else {
        return Err(ArtifactoryError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "No value present",
        ));
    };
    let repos = readable(&state, &u).await?;
    Ok(Json(layout_doc(l, &users_of(&repos, l.name))))
}

// --- ACCESS-069/070: browsers and artifact info ----------------------------

async fn native_repos(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    Path(pkg): Path<String>,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    let keys = keys_where(&repos, of_type(&pkg));
    Ok(Json(json!({ "resultsCount": keys.len(), "results": keys })))
}

/// The native browser of a repository the caller cannot see is refused
/// like the original's; a readable one is registered but not served.
async fn native_browser(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    Path(key): Path<String>,
) -> UiResult<Response> {
    let repos = readable(&state, &u).await?;
    Ok(match find(&repos, &key) {
        Some(_) => not_served(),
        None => flat(
            StatusCode::UNAUTHORIZED,
            &format!("Browse request for repo:path {key}: is forbidden."),
        ),
    })
}

async fn associated_virtuals(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    Path(key): Path<String>,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    let virtuals = keys_where(&repos, |r| {
        r.view.rclass == RClass::Virtual && r.view.members.iter().any(|m| m == &key)
    });
    Ok(Json(json!({ "virtualRepositories": virtuals })))
}

async fn included_repos(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    Path(key): Path<String>,
) -> UiResult<Response> {
    let repos = readable(&state, &u).await?;
    Ok(match find(&repos, &key) {
        Some(r) => Json(json!({ "includedRepositories": r.view.members })).into_response(),
        None => flat(
            StatusCode::NOT_FOUND,
            &format!("Unable to find repository descriptor for repo key '{key}'"),
        ),
    })
}

// --- ACCESS-071/072: repository data and Set-Me-Up -------------------------

fn repo_entry(r: &Repo, can_deploy: bool) -> Value {
    json!({
        "repoKey": r.key(),
        "repoType": r.class(),
        "packageType": r.view.package_type.display,
        "canRead": true,
        "canDeploy": can_deploy,
    })
}

async fn can_deploy(state: &SharedState, user: &AuthExtension, r: &Repo) -> UiResult<bool> {
    if r.view.rclass != RClass::Local {
        return Ok(false);
    }
    if user.is_admin {
        return Ok(true);
    }
    may_access_repo(state, user, r.id, "write")
        .await
        .map_err(db)
}

async fn entries(
    state: &SharedState,
    user: &AuthExtension,
    repos: &[&Repo],
) -> UiResult<Vec<Value>> {
    let mut out = Vec::with_capacity(repos.len());
    for r in repos {
        out.push(repo_entry(r, can_deploy(state, user, r).await?));
    }
    Ok(out)
}

async fn repo_data(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    let list: Vec<Value> = repos
        .iter()
        .map(|r| json!({ "repoKey": r.key(), "repoType": r.class(), "packageType": r.view.package_type.display }))
        .collect();
    Ok(Json(json!({ "repoList": list })))
}

async fn set_me_up(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    let all: Vec<&Repo> = repos.iter().collect();
    let af = artifactory_base(&headers, &uri);
    let base = af.trim_end_matches("/artifactory");
    let hostname = base.split("://").nth(1).unwrap_or(base);
    Ok(Json(json!({
        "repoKeyTypes": entries(&state, &u, &all).await?,
        "serverId": "arsenal",
        "hostname": hostname,
        "baseUrl": base,
    })))
}

/// The package types of the readable repositories, sorted, each once.
async fn package_types(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
) -> UiResult<Json<Vec<String>>> {
    let repos = readable(&state, &u).await?;
    let names: BTreeSet<String> = repos
        .iter()
        .map(|r| r.view.package_type.name.to_string())
        .collect();
    Ok(Json(names.into_iter().collect()))
}

async fn set_me_up_packages(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    Path(pkg): Path<String>,
) -> UiResult<Json<Vec<Value>>> {
    if PackageType::parse(&pkg).is_none() {
        return Err(ArtifactoryError::bad_request(format!(
            "Invalid package type: {pkg}"
        )));
    }
    let repos = readable(&state, &u).await?;
    let keep = of_type(&pkg);
    let typed: Vec<&Repo> = repos.iter().filter(|r| keep(r)).collect();
    Ok(Json(entries(&state, &u, &typed).await?))
}

async fn set_me_up_repository(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    Path(key): Path<String>,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    let r = find(&repos, &key)
        .ok_or_else(|| ArtifactoryError::bad_request(format!("Repository: '{key}' not found")))?;
    Ok(Json(repo_entry(r, can_deploy(&state, &u, r).await?)))
}

/// Nix trusted key and public-key file name: an unknown repository is
/// `400 "No such repo"`; the key material itself is not served.
async fn repo_key_helper(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    Path(key): Path<String>,
) -> UiResult<Response> {
    let repos = readable(&state, &u).await?;
    Ok(match find(&repos, &key) {
        Some(_) => not_served(),
        None => flat(StatusCode::BAD_REQUEST, &format!("No such repo '{key}'")),
    })
}

async fn terraform_registry(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
    Path(key): Path<String>,
) -> UiResult<Response> {
    let repos = readable(&state, &u).await?;
    match find(&repos, &key) {
        Some(_) => Ok(not_served()),
        None => Err(ArtifactoryError::not_found(format!(
            "Repository {key} does not exist"
        ))),
    }
}

// --- ACCESS-104/077: widget, onboarding, storage ----------------------------

/// Live artifacts and their bytes in `ids`.
async fn artifact_totals(state: &SharedState, ids: &[uuid::Uuid]) -> UiResult<(i64, i64)> {
    arsenal_store::query_as(
        "SELECT count(*)::BIGINT, COALESCE(SUM(size_bytes), 0)::BIGINT FROM artifacts \
         WHERE is_deleted = false AND repository_id = ANY($1)",
    )
    .bind(ids)
    .fetch_one(&state.db)
    .await
    .map_err(|e| db(AppError::Database(e.to_string())))
}

async fn artifact_count(
    State(state): State<SharedState>,
    CompatUser(u): CompatUser,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    let ids: Vec<uuid::Uuid> = repos.iter().map(|r| r.id).collect();
    let (count, _) = artifact_totals(&state, &ids).await?;
    Ok(Json(json!({
        "widgetName": "artifactCount",
        "widgetData": { "artifactCount": count },
    })))
}

fn by_class(repos: &[Repo], keep: impl Fn(&Repo) -> bool) -> Value {
    let mut map = serde_json::Map::new();
    for class in ["LOCAL", "REMOTE", "VIRTUAL", "FEDERATED"] {
        let keys = keys_where(repos, |r| keep(r) && r.class() == class);
        map.insert(class.into(), json!(keys));
    }
    Value::Object(map)
}

async fn repos_by_type(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
    Path(pkg): Path<String>,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    Ok(Json(json!({
        "hideNestedReposSupported": false,
        "repoTypeToReposKeysMap": by_class(&repos, of_type(&pkg)),
    })))
}

async fn repos_model(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
) -> UiResult<Json<Vec<Value>>> {
    let repos = readable(&state, &u).await?;
    let types: BTreeSet<&str> = repos.iter().map(|r| r.view.package_type.name).collect();
    Ok(Json(
        types
            .into_iter()
            .map(|t| {
                let keep = of_type(t);
                let keys = |c: RClass| keys_where(&repos, |r| keep(r) && r.view.rclass == c);
                json!({
                    "repoType": t,
                    "localRepoKeys": keys(RClass::Local),
                    "remoteRepoKeys": keys(RClass::Remote),
                    "virtualRepoKeys": keys(RClass::Virtual),
                })
            })
            .collect(),
    ))
}

async fn init_status(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    Ok(Json(json!({
        "hasOnlyDefaultRepos": repos.is_empty(),
        "hasLicenseAlready": true,
        "hasDefaultPassword": false,
        "hasProxies": false,
    })))
}

async fn storage_summary(
    State(state): State<SharedState>,
    CompatAdmin(u): CompatAdmin,
) -> UiResult<Json<Value>> {
    let repos = readable(&state, &u).await?;
    let mut list = Vec::with_capacity(repos.len());
    let (mut files, mut bytes) = (0i64, 0i64);
    for r in &repos {
        let (n, size) = artifact_totals(&state, &[r.id]).await?;
        files += n;
        bytes += size;
        list.push(json!({
            "repoKey": r.key(),
            "repoType": r.class(),
            "packageType": r.view.package_type.display,
            "filesCount": n,
            "usedSpaceInBytes": size,
        }));
    }
    Ok(Json(json!({
        "lastUpdatedCache": chrono::Utc::now().timestamp_millis(),
        "binariesSummary": { "binariesCount": files, "binariesSizeInBytes": bytes, "artifactsCount": files },
        "fileStoreSummary": { "storageType": "filesystem" },
        "repositoriesSummaryList": list,
    })))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_check_orders_empty_before_taken() {
        assert_eq!(name_check("", true), Some("Repository key cannot be empty"));
        assert_eq!(
            name_check(" ", false),
            Some("Repository key cannot be empty")
        );
        assert_eq!(name_check("r", true), Some("Repository key already exists"));
        assert_eq!(name_check("r", false), None);
    }

    #[test]
    fn layouts_include_maven_2_default_once() {
        let names: Vec<&str> = LAYOUTS.iter().map(|l| l.name).collect();
        assert_eq!(names.iter().filter(|n| **n == "maven-2-default").count(), 1);
        let unique: BTreeSet<&str> = names.iter().copied().collect();
        assert_eq!(unique.len(), names.len());
        // Every layout listed (bar gradle-default, which the original lists
        // but refuses on a repository) is one a repository may name.
        for n in names.iter().filter(|n| **n != "gradle-default") {
            assert!(
                crate::compat::formats::layouts::canonical(n).is_some(),
                "{n}"
            );
        }
    }

    #[test]
    fn layouts_carry_their_patterns_and_revision_regexes() {
        let find = |n: &str| LAYOUTS.iter().find(|l| l.name == n).unwrap();
        let vcs = layout_doc(find("vcs-default"), &[]);
        assert_eq!(
            vcs["artifactPathPattern"],
            "[orgPath]/[module]/[refs<tags|branches>]/[baseRev]/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]"
        );
        assert_eq!(vcs["fileIntegrationRevisionRegExp"], "[a-zA-Z0-9]{40}");
        assert_eq!(vcs["folderIntegrationRevisionRegExp"], ".*");
        let m2 = layout_doc(find("maven-2-default"), &[]);
        assert_eq!(m2["distinctiveDescriptorPathPattern"], true);
        assert_eq!(m2["folderIntegrationRevisionRegExp"], "SNAPSHOT");
    }

    #[test]
    fn layout_doc_groups_repositories_by_class() {
        let users = vec![
            ("l1".to_string(), "LOCAL".to_string()),
            ("v1".to_string(), "VIRTUAL".to_string()),
        ];
        let d = layout_doc(&LAYOUTS[0], &users);
        assert_eq!(d["name"], "maven-2-default");
        assert_eq!(d["artifactPathPattern"], LAYOUTS[0].artifact_path_pattern);
        assert!(d.get("layoutActions").is_some());
        assert_eq!(
            d["repositoryAssociations"]["localRepositories"],
            json!(["l1"])
        );
        assert_eq!(d["repositoryAssociations"]["remoteRepositories"], json!([]));
        assert_eq!(
            d["repositoryAssociations"]["virtualRepositories"],
            json!(["v1"])
        );
    }

    #[test]
    fn repository_routes_build() {
        let _ = routes();
    }
}
