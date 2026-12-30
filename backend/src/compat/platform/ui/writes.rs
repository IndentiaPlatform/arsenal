//! Write routes registered for their methods (plan task 12.5, REQ-ACCESS-084
//! to 087, 091 to 102 and 106).
//!
//! The original's web UI and a number of Artifactory API helpers accept
//! writes the fork does not serve. Each is registered here so that a plain
//! `OPTIONS` answers `200` with an `Allow` naming its methods, while the
//! write itself is refused, never answered with a silent `200`:
//!
//! - [`ACCESS_WRITES`] under `/access/api/ui` and its gateway mirror, and
//!   [`AF_WRITES`] under `/artifactory/ui` and its gateway mirror, answer
//!   an instance admin `501` in their envelope ([`refuse_access`],
//!   [`refuse_af`]); anyone else gets the admin extractor's `401`/`403`.
//!   A path the wave already reads (for example `GET /access/api/ui/groups`)
//!   gains its write methods on the same route.
//! - [`API_WRITES`] add write methods to Artifactory API routes the wave
//!   already serves for reads.
//! - [`MVP_OPTIONS`] are MVP routes that serve the writes themselves: only an
//!   `OPTIONS` answer is added, nothing else about them changes.
//! - [`CONTENT_ALLOW`] are `/artifactory/api/...` paths that reach the
//!   content dispatcher (the package-client APIs live in that URL space, so
//!   an axum route there could shadow a package path). Only their `OPTIONS`
//!   is answered, from the content dispatcher ([`content_options`]); every
//!   other method keeps the dispatcher's answer (`501` for an unserved API).

use axum::{
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{delete, options, patch, post, put, MethodRouter},
    Router,
};

use crate::compat::auth::CompatAdmin;
use crate::compat::error::{AccessError, ArtifactoryError};

use super::af::{af_route, AF_UI};
use super::views::ACCESS_UI;

/// `(path under /access/api/ui, write methods)`.
pub const ACCESS_WRITES: &[(&str, &[&str])] = &[
    ("/groups", &["DELETE", "POST"]),
    ("/groups/{name}", &["PUT"]),
    ("/groups_permissions", &["POST"]),
    ("/permissions", &["DELETE", "POST", "PUT"]),
    ("/permissions/effectivePermissions", &["POST"]),
    ("/permissions/manage_actions", &["PUT"]),
    ("/roles", &["POST"]),
    ("/roles/{name}", &["DELETE", "PUT"]),
    ("/user/ui_state", &["PUT"]),
    ("/users", &["POST"]),
    ("/users/delete", &["POST"]),
    ("/users/{name}", &["PUT"]),
    ("/users/{name}/expire_password", &["POST"]),
    ("/users/{name}/unexpire_password", &["POST"]),
    ("/users/expirePasswordForAllUsers", &["POST"]),
    ("/users/external_status", &["POST"]),
    ("/users/invite", &["POST"]),
    ("/users/inviteUsers", &["POST"]),
    ("/users/reinvite", &["POST"]),
    ("/users/unExpirePasswordForAllUsers", &["POST"]),
    ("/users/unlockAllUsers", &["POST"]),
    ("/users/unlock_users", &["POST"]),
    ("/users/user_profile/identity_token", &["POST"]),
    ("/users/user_profile/unlock", &["POST"]),
    ("/projects/{key}/environments", &["POST"]),
    ("/projects/{key}/environments/{name}", &["DELETE"]),
    ("/projects/{key}/environments/{name}/rename", &["POST"]),
    ("/projects/{key}/environments/reorder", &["POST"]),
    ("/projects/{key}/roles", &["POST"]),
    ("/projects/{key}/roles/{name}", &["DELETE", "PUT"]),
    ("/stages/{a}", &["DELETE"]),
    ("/stages/{a}/rename", &["POST"]),
    ("/stages/reorder", &["POST"]),
    ("/tokens", &["POST"]),
    ("/tokens/{a}", &["DELETE"]),
    ("/tokens/revoke_tokens", &["POST"]),
    ("/crowd", &["PUT"]),
    ("/crowd/import", &["POST"]),
    ("/crowd/search", &["POST"]),
    ("/crowd/sso/login", &["POST"]),
    ("/crowd/sso/logout", &["POST"]),
    ("/crowd/test", &["POST"]),
    ("/ldap/groups", &["POST", "PUT"]),
    ("/ldap/groups/{name}", &["DELETE"]),
    ("/ldap/groups/import", &["POST"]),
    ("/ldap/groups/search", &["POST"]),
    ("/ldap/settings", &["POST", "PUT"]),
    ("/ldap/settings/{key}", &["DELETE"]),
    ("/ldap/settings/reorder", &["POST"]),
    ("/ldap/settings/test", &["POST"]),
    ("/saml", &["POST"]),
    ("/saml/{name}", &["DELETE", "PUT"]),
    ("/saml/general_settings", &["PUT"]),
    ("/saml/key/public", &["PUT"]),
    ("/saml/login", &["POST"]),
    ("/github/dependabot/config", &["PUT"]),
    ("/github/oidc/{a}/{b}", &["DELETE"]),
    ("/github/oidc/{a}/{b}/pull_request", &["POST"]),
    ("/github/oidc/{a}/{b}/pull_request/sync", &["POST"]),
    ("/github/repositories/{a}/search", &["POST"]),
    ("/oauth/providers", &["POST"]),
    ("/oauth/providers/{name}", &["DELETE", "PUT"]),
    ("/oauth/providers/general_settings", &["PUT"]),
    ("/oidc", &["POST"]),
    ("/oidc/{name}", &["DELETE", "PUT"]),
    (
        "/oidc/{name}/identity_mappings/{mapping}",
        &["DELETE", "PUT"],
    ),
    ("/proxies", &["POST"]),
    ("/proxies/deleteProxies", &["POST"]),
    ("/proxies/{key}", &["PUT"]),
    ("/security/config", &["PUT"]),
];

/// `(path under /artifactory/ui, write methods)`.
pub const AF_WRITES: &[(&str, &[&str])] = &[
    ("/admin/repolayouts/{name}", &["DELETE"]),
    ("/admin/repolayouts/resolveRegex", &["POST"]),
    ("/admin/repolayouts/testArtPath", &["POST"]),
    ("/admin/repolayouts", &["POST", "PUT"]),
    ("/admin/repositories", &["POST", "PUT"]),
    ("/admin/repositories/createdefaultjcenterrepo", &["POST"]),
    (
        "/admin/repositories/discoversmartrepocapabilities",
        &["POST"],
    ),
    ("/admin/repositories/{a}/delete", &["DELETE"]),
    ("/admin/repositories/executeall", &["POST"]),
    ("/admin/repositories/executereplicationnow", &["POST"]),
    ("/admin/repositories/exeucteremotereplication", &["POST"]),
    (
        "/admin/repositories/federatedRepo/findMirrorBaseUrlAndRepos",
        &["POST"],
    ),
    (
        "/admin/repositories/federatedRepo/findMirrorRepos",
        &["POST"],
    ),
    ("/admin/repositories/federatedRepo/migrate/{a}", &["POST"]),
    (
        "/admin/repositories/federatedRepo/prioritization/{a}",
        &["PUT"],
    ),
    (
        "/admin/repositories/federatedRepo/validateMirror",
        &["POST"],
    ),
    ("/admin/repositories/info", &["POST"]),
    ("/admin/repositories/resolvedrepositories", &["POST"]),
    ("/admin/repositories/testlocalreplication", &["POST"]),
    ("/admin/repositories/testremote", &["POST"]),
    ("/admin/repositories/testremotereplication", &["POST"]),
    ("/admin/repositories/validatemetadatacacheperiod", &["POST"]),
    ("/admin/repositories/virtualallowedrepositories", &["POST"]),
    ("/artifactsearch/checksum", &["POST"]),
    ("/artifactsearch/deleteArtifact", &["POST"]),
    ("/artifactsearch/gavc", &["POST"]),
    ("/artifactsearch/pkg", &["POST"]),
    ("/artifactsearch/pkg/tonative", &["POST"]),
    ("/artifactsearch/property", &["POST"]),
    ("/artifactsearch/quick", &["POST"]),
    ("/artifactsearch/trash", &["POST"]),
    ("/searchResults", &["POST"]),
    ("/syntax-search", &["POST"]),
    ("/treebrowser", &["POST"]),
    ("/treebrowser/tabsAndActions", &["POST"]),
    ("/v1/native/packages/{type}", &["POST"]),
    ("/v1/native/packages/{type}/count_packages", &["POST"]),
    ("/v1/native/packages/{type}/extra_info", &["POST"]),
    ("/v1/native/packages/{type}/summary", &["POST"]),
    ("/v1/native/packages/{type}/summary/extra_info", &["POST"]),
    ("/v1/native/versions/docker/extra_info", &["POST"]),
    ("/v1/native/versions/{type}", &["POST"]),
    ("/v1/native/versions/{type}/extra_info", &["POST"]),
    ("/v1/native/versions/{type}/summary", &["POST"]),
    ("/v1/native/versions/{type}/summary/extra_info", &["POST"]),
    ("/v2/treebrowser", &["POST"]),
    ("/artifactactions/addSha256", &["POST"]),
    ("/artifactactions/allowDownload", &["POST"]),
    ("/artifactactions/calculateDebianCoordinates", &["POST"]),
    ("/artifactactions/calculateIndex", &["POST"]),
    ("/artifactactions/copy", &["POST"]),
    ("/artifactactions/delete", &["POST"]),
    ("/artifactactions/deleteversions", &["POST"]),
    ("/artifactactions/download", &["POST"]),
    ("/artifactactions/downloadWithSignedUrl", &["PUT"]),
    ("/artifactactions/emptytrash", &["POST"]),
    ("/artifactactions/migrate", &["POST"]),
    ("/artifactactions/move", &["POST"]),
    ("/artifactactions/restore", &["POST"]),
    ("/artifactactions/restore_layout", &["POST"]),
    ("/artifactactions/view", &["POST"]),
    ("/artifactactions/zap", &["POST"]),
    ("/artifactactions/zapVirtual", &["POST"]),
    ("/archiveViewSource", &["POST"]),
    ("/artifact/cancelupload", &["POST"]),
    ("/artifact/deploy", &["POST"]),
    ("/artifact/deploy/multi", &["POST"]),
    ("/artifact/upload", &["POST"]),
    ("/artifactexport/repository", &["POST"]),
    ("/artifactexport/system", &["POST"]),
    ("/artifactgeneral", &["POST"]),
    ("/artifactgeneral/artifactsCount", &["POST"]),
    ("/artifactimport/repository", &["POST"]),
    ("/artifactimport/system", &["POST"]),
    ("/artifactimport/systemUpload", &["POST"]),
    ("/artifactimport/upload", &["POST"]),
    ("/artifactproperties", &["POST", "PUT"]),
    ("/artifactwatches/remove", &["POST"]),
    ("/checksums/fix", &["POST"]),
    ("/deleteproperties", &["POST"]),
    ("/filteredResource", &["POST"]),
    ("/auth/changePassword", &["POST"]),
    ("/auth/forgotpassword", &["POST"]),
    ("/auth/loginRelatedData", &["POST"]),
    ("/auth/resetpassword", &["POST"]),
    ("/auth/validatetoken", &["POST"]),
    ("/oauth/user/tokens/{a}/{b}", &["DELETE"]),
    ("/onboarding/createDefaultRepos", &["POST"]),
    ("/onboarding/createQuickRepos", &["POST"]),
    ("/onboarding/quickstart/start", &["POST"]),
    ("/onboarding/quickstart/supported", &["POST"]),
    ("/onboarding/validateBatch", &["POST"]),
    ("/setMeUp/gradleSnippet", &["POST"]),
    ("/setMeUp/ivySnippet", &["POST"]),
    ("/setMeUp/mavenSnippet", &["POST"]),
    ("/setMeUp/repositories", &["POST"]),
    ("/userProfile", &["POST", "PUT"]),
    ("/userProfile/ssh/addKey", &["PUT"]),
    ("/userProfile/ssh/deleteKey", &["PUT"]),
    ("/permissiontargets", &["POST"]),
    ("/permissiontargets/buildPatterns", &["POST"]),
    ("/permissiontargets/delete", &["POST"]),
    ("/permissiontargets/{name}", &["PUT"]),
    ("/securityconfig", &["PUT"]),
    ("/securityconfig/unlockAllUsers", &["POST"]),
    ("/securityconfig/unlockUsers", &["POST"]),
    ("/securityconfig/unlockUsers/{a}", &["POST"]),
    ("/securityconfig/userLockPolicy", &["PUT"]),
    ("/users", &["POST"]),
    ("/users/{name}", &["PUT"]),
    ("/users/{name}/expirePassword", &["POST"]),
    ("/users/{name}/unexpirePassword", &["POST"]),
    ("/users/expirePasswordForAllUsers", &["POST"]),
    ("/users/externalStatus", &["POST"]),
    ("/users/unexpirePasswordForAllUsers", &["POST"]),
    ("/users/userDelete", &["POST"]),
    ("/generalConfig", &["PUT"]),
    ("/generalConfig/artifactory", &["PUT"]),
    ("/generalConfig/platform", &["PUT"]),
    ("/generalTabLicenses/setLicensesOnPath", &["PUT"]),
    ("/global/replications/config", &["PUT"]),
    ("/indexer", &["POST", "PUT"]),
    ("/licenses/crud", &["POST", "PUT"]),
    ("/licenses/deleteLicense", &["POST"]),
    ("/manageLicenses/add", &["POST"]),
    ("/manageLicenses/remove", &["POST"]),
    ("/propertysets", &["POST"]),
    // `/propertysets/deletePropertySet` is `compat::later::propertysets` (R.2).
    ("/propertysets/{name}", &["PUT"]),
    ("/proxies", &["POST"]),
    ("/proxies/deleteProxies", &["POST"]),
    ("/proxies/{key}", &["PUT"]),
    ("/reverseProxies", &["POST"]),
    ("/admin/security/accesstokens/revokeTokens", &["POST"]),
    ("/admin/security/certificates/add", &["POST"]),
    ("/admin/security/certificates/delete", &["POST"]),
    ("/crypto", &["POST"]),
    ("/keystore", &["DELETE"]),
    ("/keystore/add", &["POST"]),
    ("/keystore/cancel", &["POST"]),
    ("/keystore/password", &["DELETE"]),
    ("/keystore/updatePass", &["PUT"]),
    ("/keystore/upload", &["POST"]),
    ("/security/keyPairs", &["POST", "PUT"]),
    ("/security/keyPairs/delete", &["POST"]),
    ("/security/keyPairs/verify", &["POST"]),
    ("/signingkeys", &["DELETE"]),
    ("/signingkeys/install", &["POST"]),
    ("/signingkeys/update", &["PUT"]),
    ("/signingkeys/verify", &["POST"]),
    ("/sshserver/install", &["POST"]),
    ("/highAvailability/{a}", &["DELETE"]),
    ("/jcr/eula/accept", &["POST"]),
    ("/jcr/subscription/setSubscription", &["PUT"]),
    ("/maintenance/cleanUnusedCache", &["POST"]),
    ("/maintenance/cleanVirtualRepo", &["POST"]),
    ("/maintenance/compress", &["POST"]),
    ("/maintenance/garbageCollection", &["POST"]),
    ("/release/import", &["POST"]),
    ("/storagesummary/refresh", &["POST"]),
    ("/system/nodes/{a}", &["DELETE"]),
    ("/userSupport/deleteBundle/{a}", &["DELETE"]),
    ("/userSupport/generateBundle", &["POST"]),
    ("/crowd", &["PUT"]),
    ("/crowd/import", &["POST"]),
    ("/crowd/refresh", &["POST"]),
    ("/crowd/test", &["POST"]),
    ("/ldap", &["POST"]),
    ("/ldap/{key}", &["DELETE", "PUT"]),
    ("/ldap/reorder", &["POST"]),
    ("/ldap/test/{a}", &["POST"]),
    ("/ldapgroups", &["DELETE", "POST", "PUT"]),
    ("/ldapgroups/import", &["POST"]),
    ("/ldapgroups/refresh", &["POST"]),
    ("/oauth", &["POST"]),
    ("/oauth/provider", &["POST", "PUT"]),
    ("/oauth/provider/{a}", &["DELETE"]),
    ("/views/{a}", &["POST"]),
];

/// `(path under /artifactory/ui, write methods)` registered without the
/// gateway mirror: at the gateway these paths are the session routes
/// (`super::session`), which answer the same methods themselves.
pub const AF_DIRECT_WRITES: &[(&str, &[&str])] =
    &[("/auth/login", &["POST"]), ("/auth/logout", &["POST"])];

/// Write methods added to Artifactory API routes the wave serves for reads.
/// `security/:a/:b` also covers `security/auth/login`.
pub const API_WRITES: &[(&str, &[&str])] = &[
    (
        "/artifactory/api/security/{a}/{b}",
        &["DELETE", "POST", "PUT"],
    ),
    ("/artifactory/api/security/passwordSettings", &["PUT"]),
    ("/artifactory/api/ssh/key/public", &["PUT"]),
];

/// MVP routes that serve their writes: `(path, Allow)`, the route's own
/// methods.
pub const MVP_OPTIONS: &[(&str, &str)] = &[
    (
        "/artifactory/api/security/apiKey",
        "GET,HEAD,POST,PUT,DELETE",
    ),
    ("/artifactory/api/security/token", "GET,HEAD,POST"),
];

/// `OPTIONS` answers of the content URL space: `(pattern, Allow)`. A pattern
/// is matched segment by segment against the path after `/artifactory/`:
/// `*` is one segment, a final `**` one or more. The first match wins; an
/// `Allow` of `None` leaves the path to the dispatcher (the registry's own
/// `v2` paths).
pub const CONTENT_ALLOW: &[(&str, Option<&str>)] = &[
    ("api/v1/installcommands", Some("POST")),
    ("api/v1/setmeup", Some("POST")),
    ("api/security/keys/trusted/*", Some("DELETE")),
    ("api/security/users/authorization/*", Some("POST")),
    ("api/ssh/key/private", Some("PUT")),
    ("api/docker/*/v1/migrate", Some("POST")),
    ("api/docker/*/v1/reindex", Some("POST")),
    ("api/docker/*/v2/reindex/catalog", Some("POST")),
    ("api/docker/*/v2/*/reindex/tags", Some("POST")),
    ("api/docker/*/v2/replication/**", Some("GET,HEAD")),
    ("api/docker/*/v2/**", None),
    ("api/docker/*/**", Some("GET,HEAD")),
    ("api/internal/events/subscriptions/validate", Some("POST")),
    ("api/internal/upload/*/**", Some("PUT")),
    ("api/oauth2/token", Some("POST")),
    ("api/v1/uploads/*", Some("POST")),
    ("api/events/log/cleanup", Some("POST")),
    ("api/events/subscriptions/validate", Some("POST")),
    ("api/localgenerated/filter/paths", Some("POST")),
    ("api/metadata/**", Some("PATCH,DELETE")),
    ("api/metadata_server/stats/recreate", Some("POST")),
    ("api/packagesSearch/artifacts", Some("POST")),
    ("api/packagesSearch/leadFile", Some("POST")),
    ("api/repairPaths/**", Some("POST")),
    ("api/v1/cleanup/docker/orphans", Some("POST")),
    ("api/v1/cleanup/docker/orphans/stop", Some("POST")),
    ("api/v2/audit", Some("POST")),
    ("api/v2/keys/*/sign/*", Some("POST")),
    ("api/v2/keys/*/verify/*", Some("POST")),
    ("api/views/*", Some("POST")),
    // Package reindex, for every package type and repository.
    ("api/*/reindex/*", Some("POST")),
    ("api/*/*/reindex", Some("POST")),
    ("api/*/*/*/reindex", Some("POST")),
];

/// A refused web-UI write in the Access envelope.
pub async fn refuse_access(_a: CompatAdmin, uri: Uri) -> AccessError {
    AccessError::new(StatusCode::NOT_IMPLEMENTED, not_served(&uri))
}

/// A refused write in the Artifactory envelope.
pub async fn refuse_af(_a: CompatAdmin, uri: Uri) -> ArtifactoryError {
    ArtifactoryError::new(StatusCode::NOT_IMPLEMENTED, not_served(&uri))
}

fn not_served(uri: &Uri) -> String {
    format!("Not implemented: {}", uri.path())
}

/// One method router answering each of `methods` with `refuse`.
fn refusing<H, T, S>(methods: &[&str], refuse: H) -> MethodRouter<S>
where
    H: axum::handler::Handler<T, S> + Clone,
    T: 'static,
    S: Clone + Send + Sync + 'static,
{
    methods.iter().fold(MethodRouter::new(), |r, m| match *m {
        "POST" => r.merge(post(refuse.clone())),
        "PUT" => r.merge(put(refuse.clone())),
        "PATCH" => r.merge(patch(refuse.clone())),
        "DELETE" => r.merge(delete(refuse.clone())),
        other => panic!("unsupported write method {other}"),
    })
}

/// `200` with `Allow: allow`.
fn allow(allow: &'static str) -> Response {
    (
        StatusCode::OK,
        [(header::ALLOW, HeaderValue::from_static(allow))],
    )
        .into_response()
}

/// The routes of this module, merged into the platform router (whose
/// `OPTIONS` layer answers the `Allow`).
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let router = ACCESS_WRITES.iter().fold(Router::new(), |r, (p, m)| {
        super::ui_route(r, &format!("{ACCESS_UI}{p}"), refusing(m, refuse_access))
    });
    let router = AF_WRITES
        .iter()
        .fold(router, |r, (p, m)| af_route(r, p, refusing(m, refuse_af)));
    let router = AF_DIRECT_WRITES.iter().fold(router, |r, (p, m)| {
        r.route(&format!("{AF_UI}{p}"), refusing(m, refuse_af))
    });
    let router = API_WRITES
        .iter()
        .fold(router, |r, (p, m)| r.route(p, refusing(m, refuse_af)));
    MVP_OPTIONS.iter().fold(router, |r, (p, a)| {
        r.route(p, options(move || async move { allow(a) }))
    })
}

/// Whether `path` (after `/artifactory/`) matches `pattern`.
fn matches(pattern: &str, path: &str) -> bool {
    let mut segs = path.split('/');
    let mut pats = pattern.split('/').peekable();
    while let Some(p) = pats.next() {
        if p == "**" && pats.peek().is_none() {
            return segs.next().is_some();
        }
        match segs.next() {
            Some(s) if !s.is_empty() && (p == "*" || p == s) => {}
            _ => return false,
        }
    }
    segs.next().is_none()
}

/// The `Allow` of a content-space path, if [`CONTENT_ALLOW`] registers it.
pub fn content_allow(path: &str) -> Option<&'static str> {
    let rest = path.strip_prefix("/artifactory/")?;
    CONTENT_ALLOW
        .iter()
        .find(|(p, _)| matches(p, rest))
        .and_then(|(_, a)| *a)
}

/// The content dispatcher's hook: a plain `OPTIONS` on a registered
/// content-space write route answers `200` + `Allow`; anything else is
/// left to the dispatcher.
pub fn content_options(request: &Request) -> Option<Response> {
    if request.method() != Method::OPTIONS {
        return None;
    }
    content_allow(request.uri().path()).map(allow)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::platform::options::with_allow;
    use axum::body::Body;
    use tower::ServiceExt;

    /// `pattern` with every `{param}` replaced by a sample value.
    fn sample(path: &str) -> String {
        path.split('/')
            .map(|s| if s.starts_with('{') { "epdeepzz" } else { s })
            .collect::<Vec<_>>()
            .join("/")
    }

    async fn call(app: Router, method: &str, path: &str) -> Response {
        app.oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
    }

    fn allow_of(res: &Response) -> Vec<String> {
        res.headers()
            .get(header::ALLOW)
            .map(|v| v.to_str().unwrap())
            .unwrap_or("")
            .split(',')
            .map(|m| m.trim().to_string())
            .collect()
    }

    /// Every registered path, as `(concrete path, methods)`, under both of
    /// its bases.
    fn every_route() -> Vec<(String, Vec<String>)> {
        let mut out = Vec::new();
        let own = |m: &[&str]| m.iter().map(|m| m.to_string()).collect::<Vec<_>>();
        for (p, m) in ACCESS_WRITES {
            out.push((sample(&format!("{ACCESS_UI}{p}")), own(m)));
            out.push((sample(&format!("/ui/api/v1{ACCESS_UI}{p}")), own(m)));
        }
        for (p, m) in AF_WRITES {
            out.push((sample(&format!("/artifactory/ui{p}")), own(m)));
            out.push((sample(&format!("/ui/api/v1/ui{p}")), own(m)));
        }
        for (p, m) in AF_DIRECT_WRITES {
            out.push((format!("/artifactory/ui{p}"), own(m)));
        }
        for (p, m) in API_WRITES {
            out.push((sample(p), own(m)));
        }
        for (p, a) in MVP_OPTIONS {
            out.push((p.to_string(), a.split(',').map(String::from).collect()));
        }
        out
    }

    #[tokio::test]
    async fn options_lists_the_write_methods_of_every_route() {
        let app: Router = with_allow(routes());
        for (path, methods) in every_route() {
            let res = call(app.clone(), "OPTIONS", &path).await;
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            let allow = allow_of(&res);
            for m in methods {
                assert!(allow.contains(&m), "{m} {path}: {allow:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_write_is_never_answered_with_success() {
        // No caller: the admin extractor refuses before the handler.
        let app: Router = with_allow(routes());
        for (path, methods) in every_route() {
            if MVP_OPTIONS.iter().any(|(p, _)| *p == path) {
                continue;
            }
            for m in methods {
                let status = call(app.clone(), &m, &path).await.status();
                assert!(status.is_client_error(), "{m} {path}: {status}");
            }
        }
    }

    #[tokio::test]
    async fn refusals_speak_their_envelope() {
        let uri: Uri = "/access/api/ui/groups".parse().unwrap();
        let admin = || {
            CompatAdmin(crate::api::middleware::auth::AuthExtension {
                username: "admin".into(),
                is_admin: true,
                ..Default::default()
            })
        };
        let a = refuse_access(admin(), uri.clone()).await;
        assert_eq!(a.status, StatusCode::NOT_IMPLEMENTED);
        assert!(a
            .body()
            .to_string()
            .contains("Not implemented: /access/api/ui/groups"));
        let r = refuse_af(admin(), "/artifactory/ui/users".parse().unwrap())
            .await
            .into_response();
        assert_eq!(r.status(), StatusCode::NOT_IMPLEMENTED);
    }

    #[test]
    fn methods_are_known_and_tables_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for (p, m) in ACCESS_WRITES
            .iter()
            .chain(AF_WRITES)
            .chain(AF_DIRECT_WRITES)
            .chain(API_WRITES)
        {
            assert!(!m.is_empty(), "{p}");
            let _ = refusing::<_, _, ()>(m, refuse_af);
            assert!(p.starts_with('/'), "{p}");
        }
        for (p, _) in AF_WRITES {
            assert!(seen.insert(*p), "duplicate {p}");
        }
    }

    #[test]
    #[should_panic(expected = "unsupported write method")]
    fn an_unknown_method_is_refused_at_build_time() {
        let _ = refusing::<_, _, ()>(&["GET"], refuse_af);
    }

    #[test]
    fn the_platform_router_builds_with_these_routes() {
        // Overlapping methods or mismatched parameter names panic here.
        let _ = crate::compat::platform::routes();
    }

    #[test]
    fn patterns_match_whole_segments() {
        assert!(matches("api/v1/setmeup", "api/v1/setmeup"));
        assert!(!matches("api/v1/setmeup", "api/v1/setmeup/x"));
        assert!(!matches("api/v1/setmeup", "api/v1"));
        assert!(matches("api/*/reindex/*", "api/a/reindex/b"));
        assert!(!matches("api/*/reindex/*", "api//reindex/b"));
        assert!(matches("api/metadata/**", "api/metadata/a/b.txt"));
        assert!(!matches("api/metadata/**", "api/metadata"));
    }

    #[test]
    fn content_space_routes_have_their_allow() {
        for (path, method) in [
            ("/artifactory/api/v1/installcommands", "POST"),
            ("/artifactory/api/security/keys/trusted/k", "DELETE"),
            ("/artifactory/api/ssh/key/private", "PUT"),
            ("/artifactory/api/docker/r/a/b.txt", "HEAD"),
            ("/artifactory/api/docker/r/v1/migrate", "POST"),
            ("/artifactory/api/docker/r/v2/i/reindex/tags", "POST"),
            ("/artifactory/api/docker/r/v2/reindex/catalog", "POST"),
            ("/artifactory/api/docker/r/v2/replication/a/b.txt", "HEAD"),
            ("/artifactory/api/oauth2/token", "POST"),
            ("/artifactory/api/v1/uploads/urlPart", "POST"),
            ("/artifactory/api/a/b/c/reindex", "POST"),
            ("/artifactory/api/a/b/reindex", "POST"),
            ("/artifactory/api/a/reindex/b", "POST"),
            ("/artifactory/api/internal/upload/r/a/b.txt", "PUT"),
            ("/artifactory/api/metadata/a/b.txt", "PATCH"),
            (
                "/artifactory/api/repairPaths/createOrphanItems/a/b.txt",
                "POST",
            ),
            ("/artifactory/api/v2/keys/k/verify/jws", "POST"),
            ("/artifactory/api/views/k", "POST"),
        ] {
            let allow = content_allow(path).unwrap_or_else(|| panic!("{path}"));
            assert!(allow.split(',').any(|m| m == method), "{path}: {allow}");
        }
    }

    #[test]
    fn content_space_leaves_package_paths_alone() {
        for path in [
            "/artifactory/api/docker/r/v2/i/manifests/1",
            "/artifactory/api/docker/r/v2/",
            "/artifactory/api/docker/r",
            "/artifactory/api/npm/r/pkg",
            "/artifactory/api/pypi/r/simple/foo/",
            "/artifactory/r/a/b.txt",
            "/artifactory/api/v1/setmeup/x",
        ] {
            assert_eq!(content_allow(path), None, "{path}");
        }
    }

    #[test]
    fn content_options_answers_only_options() {
        let req = |m: &str| {
            Request::builder()
                .method(m)
                .uri("/artifactory/api/views/k")
                .body(Body::empty())
                .unwrap()
        };
        let res = content_options(&req("OPTIONS")).unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::ALLOW], "POST");
        assert!(content_options(&req("POST")).is_none());
    }
}
