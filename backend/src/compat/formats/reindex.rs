//! Reindex/recalculate endpoints per format (plan F0.7).
//!
//! Every format's "recalculate the index" admin call ends in [`schedule`] or
//! [`run_now`]: the repository's scopes are marked dirty in the index queue
//! (or rebuilt inline for the synchronous Debian/OPKG calls) and a short text
//! answer names the repository. The paths are recognised by the pure
//! [`classify`]:
//!
//! - `POST api/<fmt>/<key>/reindex` for nuget, conan, cocoapods, swift, pub,
//!   gems, helm (also `<subpath>/reindex`), alpine, conda, cargo, bower, hex,
//!   composer; `POST api/gems/<key>/updateIndex`;
//! - `POST api/cran/reindex/<key>`;
//! - `POST api/deb/reindex/<key>` (synchronous, `?async=1` scheduled) and
//!   `POST api/opkg/reindex/<key>` (synchronous);
//! - `POST api/deb/indexCached/<remote>-cache` (cached remotes only);
//! - `POST api/yum/<key>` (manual vs. automatic metadata calculation).
//!
//! The client-API dispatcher ([`super::api`]) hands such requests to
//! [`router`], which runs behind the compat auth layer: only admins reindex.

use axum::{
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Router,
};

use crate::api::SharedState;
use crate::compat::auth::{self, CompatAdmin};
use crate::compat::error::ArtifactoryError;
use crate::compat::security::text_ok;

use super::hooks::{self, FmtRepo};
use super::index::queue;

/// Formats whose reindex is `POST api/<seg>/<key>/reindex`, with the
/// package types (compat name and fork format name) the key must have.
const KEY_FIRST: &[(&str, &[&str])] = &[
    ("nuget", &["nuget"]),
    ("conan", &["conan"]),
    ("cocoapods", &["cocoapods"]),
    ("pods", &["cocoapods"]),
    ("swift", &["swift"]),
    ("pub", &["pub"]),
    ("gems", &["gems", "rubygems"]),
    ("helm", &["helm"]),
    ("alpine", &["alpine"]),
    ("conda", &["conda"]),
    ("cargo", &["cargo"]),
    ("bower", &["bower"]),
    ("hex", &["hex"]),
    ("composer", &["composer"]),
    ("chef", &["chef"]),
];

/// Segments whose reindex path is not a client-API segment of
/// [`super::api::SEGMENTS`] yet; [`super::api::routes`] registers their
/// reindex paths exactly. A later task that maps the segment drops them here.
pub const EXTRA_ROUTES: &[&str] = &[
    "/artifactory/api/cocoapods/{key}/reindex",
    "/artifactory/api/opkg/reindex/{key}",
];

/// What a reindex call asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Mark dirty and answer at once.
    Schedule,
    /// Mark dirty and answer `202` (Puppet's recalculation).
    Accepted,
    /// Debian: rebuild inline unless `?async=1`.
    DebReindex,
    /// OPKG: rebuild inline.
    OpkgReindex,
    /// Debian: index a cached remote (`<remote>-cache`).
    IndexCached,
    /// RPM: `POST api/yum/<key>`.
    Yum,
    /// Conan: `POST api/conan/<key>/<path>/reindex`, mark dirty and answer
    /// naming the path (REQ-AF-FORMATS-LANG-050).
    PathSchedule,
}

/// A recognised reindex request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reindex {
    pub kind: Kind,
    pub key: String,
    /// Helm partial reindex: the folder below the repository root.
    pub subpath: Option<String>,
    /// The package types the repository must have.
    pub types: &'static [&'static str],
}

impl Reindex {
    fn new(kind: Kind, key: &str, types: &'static [&'static str]) -> Self {
        Self {
            kind,
            key: key.to_string(),
            subpath: None,
            types,
        }
    }
}

/// Recognise a `POST /artifactory/api/<segment>/<first>/<rest>` as a
/// reindex call. `first` is the path segment after the format segment (the
/// key, or `reindex` / `indexCached` for the key-last forms).
pub fn classify(segment: &str, first: &str, rest: &str) -> Option<Reindex> {
    let rest = rest.trim_end_matches('/');
    let single = |s: &str| !s.is_empty() && !s.contains('/');
    match (segment, first) {
        ("cran", "reindex") if single(rest) => Some(Reindex::new(Kind::Schedule, rest, &["cran"])),
        ("deb", "reindex") if single(rest) => {
            Some(Reindex::new(Kind::DebReindex, rest, &["debian"]))
        }
        ("deb", "indexCached") if single(rest) => {
            Some(Reindex::new(Kind::IndexCached, rest, &["debian"]))
        }
        ("opkg", "reindex") if single(rest) => {
            Some(Reindex::new(Kind::OpkgReindex, rest, &["opkg"]))
        }
        ("yum", key) if rest.is_empty() && !key.is_empty() => {
            Some(Reindex::new(Kind::Yum, key, &["rpm", "yum"]))
        }
        ("puppet", key) if rest == "reindex" && !key.is_empty() => {
            Some(Reindex::new(Kind::Accepted, key, &["puppet"]))
        }
        ("gems", key) if rest == "updateIndex" => {
            Some(Reindex::new(Kind::Schedule, key, &["gems", "rubygems"]))
        }
        ("conan", key) if rest.ends_with("/reindex") && !key.is_empty() => {
            let sub = rest.trim_end_matches("/reindex").trim_matches('/');
            (!sub.is_empty()).then(|| {
                let mut r = Reindex::new(Kind::PathSchedule, key, &["conan"]);
                r.subpath = Some(sub.to_string());
                r
            })
        }
        ("helm", key) if rest.ends_with("/reindex") => {
            let sub = rest.trim_end_matches("/reindex").trim_matches('/');
            let mut r = Reindex::new(Kind::Schedule, key, &["helm"]);
            r.subpath = (!sub.is_empty()).then(|| sub.to_string());
            Some(r)
        }
        (seg, key) if rest == "reindex" && !key.is_empty() => KEY_FIRST
            .iter()
            .find(|(s, _)| *s == seg)
            .map(|(_, types)| Reindex::new(Kind::Schedule, key, types)),
        _ => None,
    }
}

/// `true` when the query asks for the asynchronous variant (`async=1`/`true`).
pub fn is_async(query: Option<&str>) -> bool {
    query
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('=').or(Some((kv, "1"))))
        .any(|(k, v)| k == "async" && matches!(v, "1" | "true"))
}

pub fn scheduled_text(key: &str) -> String {
    format!("Reindex for repository '{key}' was scheduled to run")
}

pub fn path_scheduled_text(key: &str, path: &str) -> String {
    format!("Reindex of path '{key}/{path}' was scheduled to run")
}

pub fn finished_text(key: &str) -> String {
    format!("Recalculation of index for repository '{key}' finished successfully")
}

/// The answer to a yum metadata request on a repository of `rclass`
/// whose automatic calculation is `auto`.
pub fn yum_answer(rclass: &str, auto: bool, asynchronous: bool, key: &str) -> Response {
    if rclass == "virtual" {
        return text_ok(
            StatusCode::OK,
            format!("Metadata calculation for repository '{key}' completed"),
        );
    }
    if auto && !asynchronous {
        return ArtifactoryError::new(
            StatusCode::CONFLICT,
            format!(
                "Repository '{key}' calculates its metadata automatically (auto-async): \
                 use ?async=1"
            ),
        )
        .into_response();
    }
    let status = if asynchronous {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    text_ok(
        status,
        format!("Metadata calculation for repository '{key}' accepted"),
    )
}

/// Check the repository against what the call expects.
pub fn check(r: &Reindex, repo: Option<&FmtRepo>) -> Result<(), ArtifactoryError> {
    let Some(repo) = repo else {
        return Err(ArtifactoryError::not_found(format!(
            "Repository '{}' not found",
            r.key
        )));
    };
    if !r.types.contains(&repo.package_type.as_str()) {
        return Err(ArtifactoryError::bad_request(format!(
            "Repository '{}' is not a {} repository",
            r.key, r.types[0]
        )));
    }
    if r.kind == Kind::IndexCached && repo.rclass != "remote" {
        return Err(ArtifactoryError::bad_request(format!(
            "Indexing is supported only for cached remote repositories, '{}' is not one",
            r.key
        )));
    }
    Ok(())
}

/// The index scopes a reindex marks dirty.
fn scopes(repo: &FmtRepo, subpath: Option<&str>) -> Vec<String> {
    hooks::hooks_for(&repo.package_type)
        .map(|h| h.reindex_scopes(subpath))
        .unwrap_or_default()
}

/// Mark the repository's scopes dirty; the queue rebuilds them.
pub async fn schedule(state: &SharedState, repo: &FmtRepo, subpath: Option<&str>) {
    for scope in scopes(repo, subpath) {
        queue::enqueue(state, repo.id, &scope).await;
    }
}

/// Rebuild the repository's scopes now.
pub async fn run_now(state: &SharedState, repo: &FmtRepo) -> Result<(), String> {
    let Some(h) = hooks::hooks_for(&repo.package_type) else {
        return Ok(());
    };
    for scope in h.reindex_scopes(None) {
        h.build_index(state, repo, &scope).await?;
    }
    Ok(())
}

/// The repository `key` names (`<remote>-cache` resolves to the remote).
async fn lookup(state: &SharedState, r: &Reindex) -> Option<FmtRepo> {
    if r.kind == Kind::IndexCached {
        let base = r.key.strip_suffix("-cache").unwrap_or(&r.key);
        if let Some(found) = hooks::repo(state, base).await {
            return Some(found);
        }
    }
    hooks::repo(state, &r.key).await
}

/// A reindex call on `path`, if it is one.
pub fn of_path(path: &str) -> Option<Reindex> {
    let (segment, first, rest) = super::api::split(path)?;
    classify(segment, first, rest)
}

async fn handle(_: CompatAdmin, State(state): State<SharedState>, request: Request) -> Response {
    let Some(r) = of_path(request.uri().path()) else {
        return ArtifactoryError::not_found("Not Found").into_response();
    };
    let asynchronous = is_async(request.uri().query());
    let repo = lookup(&state, &r).await;
    if let Err(e) = check(&r, repo.as_ref()) {
        return e.into_response();
    }
    let Some(repo) = repo else {
        return ArtifactoryError::not_found("Not Found").into_response();
    };
    let sync = match r.kind {
        Kind::DebReindex => !asynchronous,
        Kind::OpkgReindex => true,
        _ => false,
    };
    if sync {
        return match run_now(&state, &repo).await {
            Ok(()) => text_ok(StatusCode::OK, finished_text(&repo.key)),
            Err(e) => ArtifactoryError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!(
                    "Recalculation of index for repository '{}' failed: {e}",
                    repo.key
                ),
            )
            .into_response(),
        };
    }
    if r.kind == Kind::Yum {
        let auto = repo
            .config
            .get("calculateYumMetadata")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let answer = yum_answer(&repo.rclass, auto, asynchronous, &repo.key);
        if answer.status().is_success() {
            schedule(&state, &repo, None).await;
        }
        return answer;
    }
    schedule(&state, &repo, r.subpath.as_deref()).await;
    if r.kind == Kind::Accepted {
        return text_ok(
            StatusCode::ACCEPTED,
            format!(
                "Recalculation of index for repository '{}' was scheduled",
                repo.key
            ),
        );
    }
    if let (Kind::PathSchedule, Some(sub)) = (r.kind, r.subpath.as_deref()) {
        return text_ok(StatusCode::OK, path_scheduled_text(&repo.key, sub));
    }
    text_ok(StatusCode::OK, scheduled_text(&repo.key))
}

/// The reindex handler behind the compat auth layer. Requests reach it from
/// the client-API dispatcher, which sits outside that layer.
pub fn router(state: &SharedState) -> Router {
    Router::new()
        .route("/{*path}", post(handle))
        .layer(axum::middleware::from_fn_with_state(
            auth::CompatAuthState::new(state),
            auth::compat_auth_middleware,
        ))
        .with_state(state.clone())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn repo(pkg: &str, rclass: &str) -> FmtRepo {
        FmtRepo {
            id: Uuid::nil(),
            key: "k".into(),
            rclass: rclass.into(),
            package_type: pkg.into(),
            config: serde_json::json!({}),
        }
    }

    #[test]
    fn key_first_formats_are_recognised() {
        for seg in [
            "nuget",
            "conan",
            "cocoapods",
            "pods",
            "swift",
            "pub",
            "gems",
            "helm",
            "alpine",
            "conda",
            "cargo",
            "bower",
            "hex",
            "composer",
            "chef",
        ] {
            let r = classify(seg, "k", "reindex").unwrap_or_else(|| panic!("{seg}"));
            assert_eq!(r.kind, Kind::Schedule);
            assert_eq!(r.key, "k");
            assert_eq!(r.subpath, None);
        }
        assert_eq!(classify("go", "k", "reindex"), None);
        assert_eq!(
            classify("puppet", "k", "reindex").map(|r| r.kind),
            Some(Kind::Accepted)
        );
        assert_eq!(classify("nuget", "k", "x/reindex"), None);
        let r = classify("conan", "k", "zlib/reindex").unwrap();
        assert_eq!(
            (r.kind, r.subpath.as_deref()),
            (Kind::PathSchedule, Some("zlib"))
        );
        assert_eq!(
            classify("conan", "k", "reindex").map(|r| r.kind),
            Some(Kind::Schedule)
        );
        assert_eq!(
            path_scheduled_text("k", "zlib"),
            "Reindex of path 'k/zlib' was scheduled to run"
        );
        assert_eq!(classify("nuget", "k", ""), None);
    }

    #[test]
    fn key_last_and_special_forms() {
        let r = classify("cran", "reindex", "k").unwrap();
        assert_eq!((r.kind, r.key.as_str()), (Kind::Schedule, "k"));
        assert_eq!(classify("cran", "reindex", "a/b"), None);
        assert_eq!(
            classify("deb", "reindex", "k").unwrap().kind,
            Kind::DebReindex
        );
        assert_eq!(classify("deb", "reindex", "").map(|r| r.kind), None);
        assert_eq!(
            classify("opkg", "reindex", "k/").unwrap().kind,
            Kind::OpkgReindex
        );
        let c = classify("deb", "indexCached", "r-cache").unwrap();
        assert_eq!((c.kind, c.key.as_str()), (Kind::IndexCached, "r-cache"));
        assert_eq!(classify("yum", "k", "").unwrap().kind, Kind::Yum);
        assert_eq!(classify("yum", "k", "repodata"), None);
        let g = classify("gems", "k", "updateIndex").unwrap();
        assert_eq!(g.types, &["gems", "rubygems"]);
    }

    #[test]
    fn helm_partial_reindex_carries_the_subpath() {
        let r = classify("helm", "k", "sub/dir/reindex").unwrap();
        assert_eq!(r.subpath.as_deref(), Some("sub/dir"));
        assert_eq!(classify("helm", "k", "reindex").unwrap().subpath, None);
        assert_eq!(classify("helm", "k", "/reindex").unwrap().subpath, None);
    }

    #[test]
    fn paths_split_and_classify() {
        assert_eq!(of_path("/artifactory/api/cran/reindex/k").unwrap().key, "k");
        assert_eq!(of_path("/artifactory/api/yum/k").unwrap().kind, Kind::Yum);
        assert!(of_path("/artifactory/api/yum/").is_none());
        assert!(of_path("/other").is_none());
        assert!(of_path("/artifactory/api/helm/k/sub/reindex").is_some());
        assert!(of_path("/artifactory/api/helm/k/index.yaml").is_none());
    }

    #[test]
    fn async_flag() {
        assert!(is_async(Some("async=1")));
        assert!(is_async(Some("x=2&async=true")));
        assert!(is_async(Some("async")));
        assert!(!is_async(Some("async=0")));
        assert!(!is_async(None));
    }

    #[test]
    fn texts_name_the_repository() {
        assert!(scheduled_text("k").contains("'k'"));
        assert!(scheduled_text("k").contains("scheduled"));
        assert!(finished_text("k").contains("finished successfully"));
    }

    #[test]
    fn checks_existence_type_and_class() {
        let r = classify("helm", "k", "reindex").unwrap();
        assert_eq!(check(&r, None).unwrap_err().status, StatusCode::NOT_FOUND);
        assert_eq!(
            check(&r, Some(&repo("npm", "local"))).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert!(check(&r, Some(&repo("helm", "local"))).is_ok());
        let g = classify("gems", "k", "reindex").unwrap();
        assert!(check(&g, Some(&repo("rubygems", "local"))).is_ok());
        let c = classify("deb", "indexCached", "k").unwrap();
        assert_eq!(
            check(&c, Some(&repo("debian", "local")))
                .unwrap_err()
                .status,
            StatusCode::BAD_REQUEST
        );
        assert!(check(&c, Some(&repo("debian", "remote"))).is_ok());
    }

    #[test]
    fn yum_answers_by_class_and_mode() {
        assert_eq!(
            yum_answer("virtual", true, false, "k").status(),
            StatusCode::OK
        );
        assert_eq!(
            yum_answer("local", false, false, "k").status(),
            StatusCode::OK
        );
        assert_eq!(
            yum_answer("local", true, false, "k").status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            yum_answer("local", true, true, "k").status(),
            StatusCode::ACCEPTED
        );
    }

    #[test]
    fn formats_without_hooks_have_no_scopes() {
        assert!(scopes(&repo("generic", "local"), None).is_empty());
    }
}
