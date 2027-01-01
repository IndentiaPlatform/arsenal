//! Fixed-shape web-UI reads (plan task 12.3): the views whose answer does
//! not depend on stored data in the fork, as one table served by one
//! handler.
//!
//! Each entry names its mount, its status and its body:
//! - [`Mount::Af`] registers `/artifactory/ui<path>` and the gateway's
//!   `/ui/api/v1/ui<path>` ([`super::af::af_route`]);
//! - [`Mount::Access`] registers `/access/api/ui<path>` and its gateway
//!   mirror ([`super::ui_route`]);
//! - [`Mount::Plain`] registers the path as is.
//!
//! A message may name the route's first path parameter as `<k>` (for
//! example "No such key pair '<k>'"). JSON bodies never interpolate, so a
//! path value can never change a document's structure.
//!
//! Every entry needs a signed-in caller; [`Who::Admin`] entries (the
//! administration screens) need an effective admin, like the native admin
//! APIs they stand beside.

use axum::{
    extract::{Path, RawQuery},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::Value;

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::{AccessError, ArtifactoryError};

use super::af::{af_route, flat, NOT_SERVED};
use super::views::ACCESS_UI;

/// Where an entry is registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mount {
    Af,
    Access,
    Plain,
}

/// Who may read an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    User,
    Admin,
}

/// An entry's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body {
    /// A JSON document (the literal is checked by a unit test).
    Json(&'static str),
    /// `{"error": message}`.
    Flat(&'static str),
    /// The Artifactory envelope `{"errors":[{status,message}]}`.
    Env(&'static str),
    /// The Access envelope.
    Access(&'static str),
    /// No body.
    Empty,
    /// A redirect to the location.
    Redirect(&'static str),
    /// The info-tab reads that need `repoKey`: without it the Artifactory
    /// envelope "Repo key cannot be empty. Path: ", with it `501` (the
    /// tabs themselves are not served).
    RepoPath,
}

/// One fixed answer.
#[derive(Debug, Clone, Copy)]
pub struct Canned {
    pub mount: Mount,
    pub who: Who,
    pub path: &'static str,
    pub status: u16,
    pub body: Body,
}

const fn af(who: Who, path: &'static str, status: u16, body: Body) -> Canned {
    Canned {
        mount: Mount::Af,
        who,
        path,
        status,
        body,
    }
}

const fn acc(path: &'static str, status: u16, body: Body) -> Canned {
    Canned {
        mount: Mount::Access,
        who: Who::Admin,
        path,
        status,
        body,
    }
}

const fn plain(path: &'static str, status: u16, body: Body) -> Canned {
    Canned {
        mount: Mount::Plain,
        who: Who::Admin,
        path,
        status,
        body,
    }
}

use Body::{Empty, Env, Flat, Json as J, RepoPath};
use Who::{Admin as A, User as U};

/// The info tabs' message without a repository key.
pub const REPO_KEY_EMPTY: &str = "Repo key cannot be empty. Path: ";
const NO_TYPE: &str = "Request must specify package type.";
const NO_PACKAGE: &str = "Package name is missing";
const NO_CONTENT: &str = "argument \"content\" is null";
const NO_KEY_PAIR: &str = "No such key pair '<k>'";
const NO_PATH: &str = "Path cannot be empty.";
const BAD_REQUEST: &str = "Bad Request";

/// The fixed answers, in REQ order (ACCESS-068..078, 103..105, 108).
pub const CANNED: &[Canned] = &[
    // ACCESS-068: repository administration helpers.
    af(A, "/admin/repositories/availablerepositories", 400, Flat(NO_TYPE)),
    af(A, "/admin/repositories/indexeravailablerepositories", 400, Flat(NO_TYPE)),
    af(A, "/admin/repositories/repoKeyLengthLimits", 400,
        Flat("Query params 'repoType' and 'repoPackageType' are required")),
    af(A, "/admin/repositories/defaultvalues", 200, J(r#"{"defaultModels":{}}"#)),
    af(A, "/admin/repositories/federatedRepo/buildInfo", 200,
        J(r#"{"buildInfoRepo":"artifactory-build-info","enableConvert":false}"#)),
    af(A, "/admin/repositories/indexingStats/{key}", 200,
        J(r#"{"packageType":null,"p50Ms":0,"p95Ms":0,"p99Ms":0}"#)),
    af(A, "/admin/repositories/remoteurls/{key}", 200, J("[]")),
    // ACCESS-069: native and tree browsers.
    af(U, "/nativeBrowser", 404, Env(r#"{"error":"Repository Path Not Found"}"#)),
    af(U, "/treebrowser/general", 200,
        J(r#"{"trashEnabled":false,"treebrowserFolderCompact":true}"#)),
    af(U, "/treebrowser/repoOrder", 200,
        J(r#"["DISTRIBUTION","LOCAL","FEDERATED","REMOTE","VIRTUAL"]"#)),
    af(U, "/v1/native/packages/show_extra_info", 200, J(r#"{"showExtraInfo":false}"#)),
    af(U, "/v1/native/packages/{type}/extra_info", 400, Flat(NO_PACKAGE)),
    af(U, "/v1/native/packages/{type}/total_downloads", 400, Flat(NO_PACKAGE)),
    af(U, "/v1/native/versions/{type}/{key}", 400,
        Flat("repoKey or packageName or versionName is missing")),
    af(U, "/v1/native/versions/{type}/total_downloads/{key}", 400, Flat(NO_PACKAGE)),
    af(U, "/v1/native/versions/{type}/builds", 400, Env(NO_PATH)),
    af(U, "/v1/native/versions/{type}/props", 400, Env(NO_PATH)),
    af(U, "/v1/native/versions/{type}/readme", 204, Empty),
    // ACCESS-070: artifact actions and info tabs.
    af(U, "/artifactactions/deleteversions", 400, RepoPath),
    af(U, "/artifactactions/downloadfolder", 400, RepoPath),
    af(U, "/artifactactions/downloadfolderinfo", 400, RepoPath),
    af(U, "/artifactpermissions", 400, RepoPath),
    af(U, "/artifactproperties", 400, RepoPath),
    af(U, "/artifactwatches", 400, RepoPath),
    af(U, "/artifactwatches/status", 400, RepoPath),
    af(U, "/dependencydeclaration", 400, RepoPath),
    af(U, "/predefinevalues", 400, RepoPath),
    af(U, "/repopropertyset", 400, RepoPath),
    // ACCESS-071: search.
    af(U, "/artifactsearch/pkg", 400, Flat("Unsupported package")),
    af(U, "/artifactsearch/property/keyvalue", 200, J("[]")),
    af(U, "/autoCompleteRepodata", 200,
        J(r#"{"totalRequiredDataAmount":0,"continueState":-1,"data":[]}"#)),
    // ACCESS-072: Set-Me-Up.
    af(U, "/setMeUp/AIEditorExtensionGenerateToken", 400, Env("Missing repo key parameter")),
    af(U, "/setMeUp/downloadBuildGradle", 400, Env(NO_CONTENT)),
    af(U, "/setMeUp/downloadBuildIvy", 400, Env(NO_CONTENT)),
    af(U, "/setMeUp/downloadBuildMaven", 400, Env(NO_CONTENT)),
    af(U, "/setMeUp/gradleSettings", 200,
        J(r#"{"libsPublisher":[],"pluginResolver":[],"libsResolver":[],"layouts":["maven-2-default","gradle-default","ivy-default"]}"#)),
    af(U, "/setMeUp/ivySettings", 200,
        J(r#"{"libsRepository":[],"libsRepositoryLayout":["ivy-default","maven-2-default"]}"#)),
    af(U, "/setMeUp/mavenSettings", 200,
        J(r#"{"releases":[],"pluginReleases":[],"snapshots":[],"pluginSnapshots":[]}"#)),
    af(U, "/setMeUp/reverseProxyData", 400, Flat("User has no permission on ")),
    // ACCESS-073: authentication helpers.
    af(U, "/auth/canAnnotate", 400, RepoPath),
    af(U, "/auth/issaml", 200, J(r#"{"isSamlAuthentication":false}"#)),
    af(U, "/auth/reauthenticate/{realm}/{user}", 200, J(r#"{"status":false}"#)),
    af(U, "/auth/redirect", 400, Flat(
        "Cannot redirect to requested service, access token could not be extracted and verified from request")),
    af(U, "/auth/reset-password", 307, Body::Redirect("/ui/auth/reset-password")),
    af(U, "/auth/screen/footer", 200,
        J(r#"{"userLogo":false,"haConfigured":false,"platformId":"arsenal","licenseInfo":null,"serverName":"arsenal"}"#)),
    af(U, "/auth/screen/globalState", 200, J(r#"{"messages":[],"state":{}}"#)),
    af(U, "/auth/screen/logo", 400, Env(r#"{"error":"no user logo found"}"#)),
    af(U, "/oauth/user/tokens", 200, J("[]")),
    // ACCESS-074: permission pickers and projects.
    af(A, "/permissiontargets/groups/{name}", 400, Env("Could not create repoPath.")),
    af(A, "/permissiontargets/users/{name}", 400, Env("Could not create repoPath.")),
    af(A, "/projects/unassigned/statistics", 200, J("[]")),
    // ACCESS-075: general configuration.
    af(A, "/generalConfig", 200,
        J(r#"{"customUrlBase":null,"hasCloudProviderSupportingRedirection":false,"customPlatformUrlBase":null,"fileUploadMaxSize":100,"forceBaseUrl":false}"#)),
    af(A, "/generalConfig/artifactory", 200,
        J(r#"{"fileUploadMaxSize":100,"itemsBrowserPagingSize":1000,"globalOfflineMode":false,"showAddonSettings":false}"#)),
    af(A, "/generalConfig/data", 200, Empty),
    af(A, "/generalConfig/platform", 200,
        J(r#"{"customUrlBase":null,"forceBaseUrl":false,"dateFormat":"dd-MM-yy HH:mm:ss z","helpLinksEnabled":true}"#)),
    af(A, "/generalTabLicenses", 200, J("[]")),
    af(A, "/generalTabLicenses/getArchiveLicenseFile", 400, RepoPath),
    af(A, "/global/replications/config", 200,
        J(r#"{"blockPullReplications":false,"blockPushReplications":false}"#)),
    af(A, "/indexer", 200,
        J(r#"{"enabled":false,"cronExp":"0 23 5 * * ?","includedRepos":[],"excludedRepos":[]}"#)),
    af(A, "/propertysets", 200, J("[]")),
    af(A, "/propertysets/{name}", 404, Flat("Property set '<k>' does not exists")),
    af(A, "/proxies", 200, J("[]")),
    af(A, "/proxies/{key}", 200, J("{}")),
    af(A, "/proxies/getNonAdminProxies", 200, J("[]")),
    af(A, "/proxies/proxyKeys", 200, J("[]")),
    af(A, "/trashcan/disableStrategy", 200, J(r#"{"action":"NONE"}"#)),
    // ACCESS-076: keys, keystore, certificates, signing keys, SSH.
    plain("/artifactory/api/security/keypair/{name}/public", 404, Env(NO_KEY_PAIR)),
    plain("/artifactory/api/ssh/key/public", 404,
        Env("No public SSH server key exists in Artifactory")),
    af(A, "/admin/security/certificates/details", 400,
        Flat("Invalid request. Certificate name cannot be empty.")),
    af(A, "/admin/security/certificates/getAllCertificates", 200, J("[]")),
    af(A, "/crypto", 200, J(r#"{"hasMasterKey":true}"#)),
    af(A, "/crypto/{name}", 200, J(r#"{"hasMasterKey":true}"#)),
    // `/keystore` is `later/admin.rs` (403 "Forbidden" like `api/keystore`, R.1).
    af(A, "/security/keyPairs", 200, J("[]")),
    af(A, "/security/keyPairs/{name}", 400, Flat(NO_KEY_PAIR)),
    af(A, "/security/keyPairs/{name}/public", 400, Flat(NO_KEY_PAIR)),
    af(A, "/signingkeys", 200, J(r#"{"publicKeyInstalled":false,"privateKeyInstalled":false}"#)),
    // ACCESS-077: system.
    af(A, "/events/domains", 200, J(
        r#"[{"id":"artifact","name":"Artifact","service":"artifactory"},{"id":"artifact_property","name":"Artifact property","service":"artifactory"},{"id":"docker","name":"Docker","service":"artifactory"},{"id":"build","name":"Build","service":"artifactory"},{"id":"release_bundle","name":"Release bundle","service":"artifactory"}]"#)),
    af(A, "/jcr/eula", 200, J(r#"{"content":""}"#)),
    af(A, "/jcr/eula/required", 200, J(r#"{"required":false}"#)),
    af(A, "/jcr/subscription/getSubscription", 200, J(r#"{"emails":[]}"#)),
    af(A, "/metadataMigrationStatus", 200, J(r#"{"metadataMigrationInProgress":false}"#)),
    af(A, "/release/import/browse", 200,
        J(r#"{"roots":[],"fileSystemItems":[],"windows":false}"#)),
    af(A, "/storagesummary/projects", 200, J("[]")),
    af(A, "/storagesummary/refresh/status", 200, J(r#"{"calculating":false}"#)),
    af(A, "/subscription/blockedUsages", 400, Flat("This request is only for Free Tier.")),
    af(A, "/subscription/getUpgradeInfo", 200, J(r#"{"purchaseUrl":null}"#)),
    af(A, "/userSupport/downloadBundle/{name}", 200, Empty),
    af(A, "/userSupport/listBundles", 200, Empty),
    // ACCESS-078: identity providers (Artifactory side).
    af(A, "/crowd", 200, J(
        r#"{"enableIntegration":false,"serverUrl":null,"applicationName":null,"sessionValidationInterval":0,"useDefaultProxy":false,"noAutoUserCreation":true,"directAuthentication":false}"#)),
    af(A, "/ldap", 200, J("[]")),
    af(A, "/ldap/{key}", 200, J(
        r#"{"enabled":true,"ldapUrl":null,"search":{"searchFilter":"uid={0}","searchBase":null,"searchSubTree":true,"managerDn":null},"autoCreateUser":true,"emailAttribute":"mail","ldapPoisoningProtection":true,"allowUserToAccessProfile":false,"pagingSupportEnabled":true}"#)),
    af(A, "/ldapgroups", 200, J("[]")),
    af(A, "/oauth", 200, J(
        r#"{"enabled":false,"persistUsers":false,"allowUserToAccessProfile":false,"availableTypes":[{"type":"github"},{"type":"google"},{"type":"openId"},{"type":"cloudfoundry"}],"providers":[]}"#)),
    af(A, "/oauth/central", 200, J(r#"{"availableProviders":[]}"#)),
    af(A, "/saml/config", 200, J(
        r#"{"enableIntegration":false,"loginUrl":null,"logoutUrl":null,"serviceProviderName":null,"noAutoUserCreation":false,"allowUserToAccessProfile":false}"#)),
    // ACCESS-103: Access UI security config, proxies and GitHub integration.
    acc("/github/dependabot/config", 200, J(r#"{"enable":false}"#)),
    acc("/github/installations/{id}/exists", 200, J(r#"{"integration":false}"#)),
    acc("/github/orgs", 200, J("[]")),
    acc("/github/repositories", 200, J("[]")),
    acc("/github/session_installation_id", 200, J(r#"{"session_key":null,"central_url":null}"#)),
    acc("/proxies", 200, J("[]")),
    acc("/proxies/{key}", 404, Body::Access("Proxy configuration not found for key: <k>")),
    acc("/proxies/getNonAdminProxies", 200, J("[]")),
    acc("/proxies/proxyKeys", 200, J("[]")),
    acc("/security/config/projects", 200, J(
        r#"{"allow_anonymous_in_projects":false,"hide_global_oidc_identity_mappings_from_project_admins":false}"#)),
    acc("/security/loginRelatedData", 200, J(
        r#"{"canRememberMe":true,"passwordAutocompleteEnabled":true,"samlAuthenticationData":null,"oauthProviders":[]}"#)),
    // ACCESS-104: home widgets and onboarding.
    af(U, "/home/widget/addon", 200, J(r#"{"widgetName":"addon","widgetData":{"addons":[]}}"#)),
    af(U, "/home/widget/info", 200, J(r#"{"widgetName":"info","widgetData":{}}"#)),
    af(U, "/home/widget/latestBuilds", 200,
        J(r#"{"widgetName":"latestBuilds","widgetData":{"mostRecentBuilds":[]}}"#)),
    af(U, "/home/widget/mostDownloaded", 200,
        J(r#"{"widgetName":"mostDownloaded","widgetData":{"mostDownloaded":[]}}"#)),
    af(A, "/onboarding/quickstart/status", 400, Env(BAD_REQUEST)),
    af(A, "/onboarding/quickstart/supported", 400, Env(BAD_REQUEST)),
    af(A, "/onboarding/reposStates", 200, J(r#"{"repoStates":{}}"#)),
    // ACCESS-105: validation helpers (the value is a query parameter).
    af(U, "/crontime", 400, Flat("emptyCron")),
    af(U, "/reverseProxies/checkPort", 400, Env("For input string: \"\"")),
    af(U, "/validations/dateformat", 400, Flat("Please enter a valid date format")),
    af(U, "/validations/name", 400, Flat("Name cannot be blank")),
    af(U, "/validations/propertyname", 400, Env(
        "Name must begin with a letter, cannot contain a whitespace, and cannot contain the following special characters: )(}{][*+^$\\/~`!@#%&<>;=,\u{b1}\u{a7}.")),
    af(U, "/validations/range", 400, Flat("The key:  dose not exist.")),
    af(U, "/validations/uniqueid", 400, Flat("ID cannot be empty")),
    af(U, "/validations/xmlname", 400, Flat("Invalid XML name")),
    // ACCESS-108's log shipping read is `compat::access_ext::logshipping`
    // (Bearer only, with its write; REQ-INTEGRATIONS-019, 038).
];

/// `message` with `<k>` replaced by the path parameter, if any.
fn named(message: &str, param: Option<&str>) -> String {
    match param {
        Some(p) => message.replace("<k>", p),
        None => message.to_string(),
    }
}

/// Whether the query carries a non-empty `repoKey`.
fn has_repo_key(query: Option<&str>) -> bool {
    query.is_some_and(|q| {
        q.split('&')
            .filter_map(|kv| kv.split_once('='))
            .any(|(k, v)| k == "repoKey" && !v.is_empty())
    })
}

/// The answer of `c`; `param` is the route's first path parameter.
pub fn answer(c: &Canned, param: Option<&str>, query: Option<&str>) -> Response {
    let status = StatusCode::from_u16(c.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    match c.body {
        Body::Json(doc) => {
            let v: Value = serde_json::from_str(doc).unwrap_or(Value::Null);
            (status, Json(v)).into_response()
        }
        Body::Flat(m) => flat(status, &named(m, param)),
        Body::Env(m) => ArtifactoryError::new(status, named(m, param)).into_response(),
        Body::Access(m) => AccessError::new(status, named(m, param)).into_response(),
        Body::Empty => status.into_response(),
        Body::Redirect(to) => (status, [(header::LOCATION, to)]).into_response(),
        Body::RepoPath if has_repo_key(query) => {
            ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, NOT_SERVED).into_response()
        }
        Body::RepoPath => ArtifactoryError::bad_request(REPO_KEY_EMPTY).into_response(),
    }
}

fn method_router(c: &'static Canned) -> axum::routing::MethodRouter<SharedState> {
    let with_param = c.path.contains(':');
    match (c.who, with_param) {
        (Who::User, false) => {
            get(
                move |_: CompatUser, RawQuery(q): RawQuery| async move { answer(c, None, q.as_deref()) },
            )
        }
        (Who::Admin, false) => get(move |_: CompatAdmin, RawQuery(q): RawQuery| async move {
            answer(c, None, q.as_deref())
        }),
        (Who::User, true) => get(
            move |_: CompatUser, Path(p): Path<Vec<(String, String)>>, RawQuery(q): RawQuery| async move {
                answer(c, p.first().map(|(_, v)| v.as_str()), q.as_deref())
            },
        ),
        (Who::Admin, true) => get(
            move |_: CompatAdmin, Path(p): Path<Vec<(String, String)>>, RawQuery(q): RawQuery| async move {
                answer(c, p.first().map(|(_, v)| v.as_str()), q.as_deref())
            },
        ),
    }
}

/// The routes of [`CANNED`].
pub fn routes() -> Router<SharedState> {
    CANNED.iter().fold(Router::new(), |r, c| {
        let m = method_router(c);
        match c.mount {
            Mount::Af => af_route(r, c.path, m),
            Mount::Access => super::ui_route(r, &format!("{ACCESS_UI}{}", c.path), m),
            Mount::Plain => r.route(c.path, m),
        }
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use serde_json::json;

    const NO_REPO: &str = "No such repo '<k>'";

    async fn body_of(r: Response) -> (StatusCode, Value) {
        let status = r.status();
        #[allow(clippy::disallowed_methods)]
        let bytes = to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[test]
    fn every_json_literal_parses_and_statuses_are_valid() {
        for c in CANNED {
            if let Body::Json(doc) = c.body {
                serde_json::from_str::<Value>(doc).unwrap_or_else(|e| panic!("{}: {e}", c.path));
            }
            assert!(StatusCode::from_u16(c.status).is_ok(), "{}", c.path);
        }
    }

    #[test]
    fn paths_are_unique_per_mount() {
        let mut seen = std::collections::HashSet::new();
        for c in CANNED {
            assert!(seen.insert((c.mount, c.path)), "duplicate {}", c.path);
        }
    }

    #[test]
    fn placeholder_messages_sit_on_routes_with_a_parameter() {
        for c in CANNED {
            let m = match c.body {
                Body::Flat(m) | Body::Env(m) | Body::Access(m) => m,
                _ => continue,
            };
            if m.contains("<k>") {
                assert!(c.path.contains('{'), "{}", c.path);
            }
        }
    }

    #[test]
    fn named_replaces_only_the_placeholder() {
        assert_eq!(named(NO_KEY_PAIR, Some("x")), "No such key pair 'x'");
        assert_eq!(named(NO_REPO, None), NO_REPO);
    }

    #[test]
    fn repo_key_detection() {
        assert!(!has_repo_key(None));
        assert!(!has_repo_key(Some("repoKey=")));
        assert!(!has_repo_key(Some("path=a")));
        assert!(has_repo_key(Some("path=a&repoKey=r")));
    }

    #[tokio::test]
    async fn bodies_render_in_their_envelope() {
        let c = af(U, "/x/{k}", 400, Flat(NO_REPO));
        let (s, v) = body_of(answer(&c, Some("r1"), None)).await;
        assert_eq!(
            (s, v),
            (
                StatusCode::BAD_REQUEST,
                json!({"error": "No such repo 'r1'"})
            )
        );

        let c = af(U, "/x", 400, Env(NO_PATH));
        let (_, v) = body_of(answer(&c, None, None)).await;
        assert_eq!(v["errors"][0]["message"], NO_PATH);

        let c = acc(
            "/p/{key}",
            404,
            Body::Access("Proxy configuration not found for key: <k>"),
        );
        let (s, v) = body_of(answer(&c, Some("p"), None)).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert!(v
            .to_string()
            .contains("Proxy configuration not found for key: p"));

        let c = af(U, "/x", 400, RepoPath);
        let (s, v) = body_of(answer(&c, None, Some("path=a"))).await;
        assert_eq!(
            (s, v["errors"][0]["message"].clone()),
            (StatusCode::BAD_REQUEST, json!(REPO_KEY_EMPTY))
        );
        let (s, _) = body_of(answer(&c, None, Some("repoKey=r"))).await;
        assert_eq!(s, StatusCode::NOT_IMPLEMENTED);

        let c = af(U, "/x", 307, Body::Redirect("/ui/auth/reset-password"));
        let r = answer(&c, None, None);
        assert_eq!(r.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(r.headers()[header::LOCATION], "/ui/auth/reset-password");

        let c = af(U, "/x", 204, Empty);
        let r = answer(&c, None, None);
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    #[test]
    fn canned_routes_build() {
        let _ = routes();
    }
}
