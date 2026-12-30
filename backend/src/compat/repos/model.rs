//! Artifactory repository configuration ⇄ fork repository mapping.
//!
//! Pure functions only (no I/O), so every rule here is unit-tested:
//!
//! - `rclass` / `packageType` ⇄ [`RepositoryType`] / [`RepositoryFormat`];
//! - key syntax (DEEP-REPO-015/069, REQ-REPOS-007/008);
//! - the per-class defaults (DEEP-REPO-001/006/009/011/080-083,
//!   REQ-PROXY-001) and the whitelist of stored fields: a body field that is
//!   neither a core field nor in the defaults template is dropped
//!   (REQ-REPOS-015);
//! - rendering of the config document a `GET` returns.

use serde_json::{json, Map, Value};

use crate::models::repository::{RepositoryFormat, RepositoryType};

/// Longest key of a local or virtual repository (DEEP-REPO-069).
pub const MAX_KEY_LEN: usize = 64;
/// Longest key of a remote repository: its cache companion appends `-cache`.
pub const MAX_REMOTE_KEY_LEN: usize = 58;
/// Suffix reserved for the cache companion of a remote (REQ-REPOS-008).
pub const CACHE_SUFFIX: &str = "-cache";
/// What a config read shows instead of a stored upstream password
/// (REQ-REPOS-025). Writing it back leaves the stored password alone.
pub const REDACTED_PASSWORD: &str = "**********";

/// Fields that map onto the fork's own columns and tables; never stored in
/// `compat_repo_config.config`.
pub const CORE_FIELDS: [&str; 8] = [
    "key",
    "rclass",
    "packageType",
    "description",
    "url",
    "username",
    "password",
    "repositories",
];

/// Compat field of an npm virtual (R34): `true` makes its `dist-tags.latest`
/// the highest of the members' own `latest` tags (REQ-NPM-025), `false` (or
/// absent) keeps the fork's first-member-wins. A virtual created through
/// `/artifactory/api/repositories` gets `true` ([`set_create_defaults`]); a
/// native virtual, even one later updated through that API, stays `false`
/// until the field is set explicitly. Other repositories drop the field.
pub const NPM_LATEST_HIGHEST_FIELD: &str = "npmLatestHighestWins";

/// Whether [`NPM_LATEST_HIGHEST_FIELD`] means anything for a repository.
pub fn has_npm_latest_field(rclass: RClass, pkg: &PackageType) -> bool {
    rclass == RClass::Virtual && pkg.format == RepositoryFormat::Npm
}

/// Compat-only defaults of a repository created through the Artifactory API
/// that a native repository does not get: an npm virtual answers the highest
/// member `latest` unless the create body said otherwise (R34).
pub fn set_create_defaults(stored: &mut Map<String, Value>, rclass: RClass, pkg: &PackageType) {
    if has_npm_latest_field(rclass, pkg) && !stored.contains_key(NPM_LATEST_HIGHEST_FIELD) {
        stored.insert(NPM_LATEST_HIGHEST_FIELD.into(), Value::Bool(true));
    }
}

/// Optional fields that have no default (absent until supplied, DEEP-REPO-083
/// and DEEP-REPO-082) but are stored when given.
const OPTIONAL_FIELDS: [&str; 7] = [
    NPM_LATEST_HIGHEST_FIELD,
    "defaultDeploymentRepo",
    "propertySets",
    "remoteRepoLayoutRef",
    "queryParams",
    "externalDependenciesPatterns",
    "customHttpHeaders",
];

/// Artifactory repository class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RClass {
    Local,
    Remote,
    Virtual,
    /// A fork local repository reported as federated (formats F0.3).
    Federated,
}

impl RClass {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "remote" => Some(Self::Remote),
            "virtual" => Some(Self::Virtual),
            "federated" => Some(Self::Federated),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::Virtual => "virtual",
            Self::Federated => "federated",
        }
    }

    /// The `type` of a list entry and the key of a configurations group.
    pub fn list_type(self) -> &'static str {
        match self {
            Self::Local => "LOCAL",
            Self::Remote => "REMOTE",
            Self::Virtual => "VIRTUAL",
            Self::Federated => "FEDERATED",
        }
    }

    /// The fork's repository type behind this class.
    pub fn repo_type(self) -> RepositoryType {
        match self {
            Self::Local | Self::Federated => RepositoryType::Local,
            Self::Remote => RepositoryType::Remote,
            Self::Virtual => RepositoryType::Virtual,
        }
    }

    /// The class of a fork repository. Staging repositories are hosted, so
    /// they are shown as local.
    pub fn of(repo_type: &RepositoryType) -> Self {
        match repo_type {
            RepositoryType::Remote => Self::Remote,
            RepositoryType::Virtual => Self::Virtual,
            RepositoryType::Local | RepositoryType::Staging => Self::Local,
        }
    }
}

/// An Artifactory package type: its wire name, its display name (list
/// entries) and the fork format that serves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageType {
    pub name: &'static str,
    pub display: &'static str,
    pub format: RepositoryFormat,
}

/// Every supported package type. The first entry for a fork format is the
/// one reported for a repository that has no stored package type.
fn package_types() -> Vec<PackageType> {
    use RepositoryFormat as F;
    [
        ("generic", "Generic", F::Generic),
        ("maven", "Maven", F::Maven),
        ("gradle", "Gradle", F::Gradle),
        ("sbt", "SBT", F::Sbt),
        ("npm", "Npm", F::Npm),
        ("pypi", "Pypi", F::Pypi),
        ("docker", "Docker", F::Docker),
        ("oci", "OCI", F::Docker),
        ("helmoci", "HelmOCI", F::HelmOci),
        ("helm", "Helm", F::Helm),
        ("nuget", "NuGet", F::Nuget),
        ("go", "Go", F::Go),
        ("gems", "Gems", F::Rubygems),
        // an rpm repository is listed as YUM (REQ-TF-101..103); its config says `rpm`
        ("rpm", "YUM", F::Rpm),
        ("yum", "YUM", F::Rpm),
        ("debian", "Debian", F::Debian),
        ("conan", "Conan", F::Conan),
        ("cargo", "Cargo", F::Cargo),
        ("terraform", "Terraform", F::Terraform),
        ("alpine", "Alpine", F::Alpine),
        ("composer", "Composer", F::Composer),
        ("cocoapods", "CocoaPods", F::Cocoapods),
        ("swift", "Swift", F::Swift),
        ("pub", "Pub", F::Pub),
        ("conda", "Conda", F::CondaNative),
        ("chef", "Chef", F::Chef),
        ("puppet", "Puppet", F::Puppet),
        ("ansible", "Ansible", F::Ansible),
        ("gitlfs", "GitLfs", F::Gitlfs),
        ("vagrant", "Vagrant", F::Vagrant),
        ("opkg", "Opkg", F::Opkg),
        ("p2", "P2", F::P2),
        ("cran", "CRAN", F::Cran),
        ("huggingfaceml", "HuggingFaceML", F::Huggingface),
        ("releasebundles", "ReleaseBundles", F::Generic),
    ]
    .into_iter()
    // Then core's extra rows, then the formats wave's (ivy, hex, luarocks,
    // ...); a name keeps its first row only.
    .chain(super::pkg_extra::rows())
    .chain(crate::compat::formats::types::extra_package_types())
    .scan(std::collections::HashSet::new(), |seen, row| {
        Some(seen.insert(row.0).then_some(row))
    })
    .flatten()
    .map(|(name, display, format)| PackageType {
        name,
        display,
        format,
    })
    .collect()
}

impl PackageType {
    /// Look a package type up by its wire name, case-insensitively.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.to_ascii_lowercase();
        // names the Terraform provider sends for a type listed under another
        // name (REQ-TF-101/102); then the formats wave's aliases
        let s = match s.as_str() {
            "terraform_module" | "terraform_provider" | "terraformmodule" | "terraformprovider" => {
                "terraform".to_string()
            }
            _ => s,
        };
        let s = crate::compat::formats::types::canonical_name(&s);
        package_types().into_iter().find(|p| p.name == s)
    }

    /// The package type reported for a fork format without a stored one.
    pub fn of(format: &RepositoryFormat) -> Self {
        package_types()
            .into_iter()
            .find(|p| &p.format == format)
            .unwrap_or_else(|| Self {
                name: format.as_key(),
                display: format.as_key(),
                format: format.clone(),
            })
    }

    pub(crate) fn is_docker_family(&self) -> bool {
        matches!(self.name, "docker" | "oci" | "helmoci")
    }

    /// Default `repoLayoutRef` of the package type.
    pub fn default_layout(&self) -> &'static str {
        match self.name {
            "maven" => "maven-2-default",
            "gradle" => "gradle-default",
            "sbt" => "sbt-default",
            "npm" => "npm-default",
            "nuget" => "nuget-default",
            "go" => "go-default",
            "conan" => "conan-default",
            "cargo" => "cargo-default",
            "composer" => "composer-default",
            "puppet" => "puppet-default",
            "swift" => "swift-default",
            "bower" => "bower-default",
            "ivy" => "ivy-default",
            "vcs" => "vcs-default",
            "ansible" => "ansible-default",
            "nix" => "nix-default",
            _ => "simple-default",
        }
    }

    /// Whether a virtual of this package type may hold `member`: a generic
    /// virtual mixes any type, every other one only its own (REQ-REPOS-010).
    pub fn accepts_member(&self, member: &RepositoryFormat) -> bool {
        self.name == "generic"
            || &self.format == member
            || crate::compat::formats::types::extra_member(self.name, member)
    }
}

/// Validate a repository key (REQ-REPOS-007/008, DEEP-REPO-004/015/069).
pub fn validate_key(key: &str, rclass: RClass, pkg: &PackageType) -> Result<(), String> {
    if key.is_empty() || key == "." || key == ".." {
        return Err("Repository key cannot be empty or a dot path".to_string());
    }
    if let Some(c) = key
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
    {
        return Err(format!(
            "Repository key '{key}' contains the illegal character '{c}'"
        ));
    }
    let max = match rclass {
        RClass::Remote => MAX_REMOTE_KEY_LEN,
        _ => MAX_KEY_LEN,
    };
    if key.len() > max {
        return Err(format!(
            "Repository key '{key}' is longer than {max} characters"
        ));
    }
    if key.ends_with(CACHE_SUFFIX) {
        return Err(format!(
            "Repository key '{key}' cannot end with '{CACHE_SUFFIX}'"
        ));
    }
    // Reserved prefixes and per-type character rules (PLAN-core 2.2.2).
    super::pkg_extra::key_rule(key, pkg)?;
    if pkg.is_docker_family() && key.chars().any(|c| c.is_ascii_uppercase()) {
        return Err(format!(
            "Repository key '{key}' of a Docker repository must be lowercase"
        ));
    }
    Ok(())
}

/// A remote's `url` must be an absolute http(s) URL (REQ-REPOS-009).
pub fn validate_url(url: &str) -> Result<(), String> {
    match url::Url::parse(url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => Ok(()),
        _ => Err(format!("Invalid remote repository url '{url}'")),
    }
}

/// Whether a create/update `Content-Type` is acceptable: JSON or one of the
/// vendor repository-configuration media types. A missing content type is
/// tolerated (some clients send none with a JSON body).
pub fn is_json_content_type(content_type: Option<&str>) -> bool {
    let Some(ct) = content_type else {
        return true;
    };
    let essence = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    essence == "application/json"
        || (essence.starts_with("application/vnd.org.jfrog.artifactory.repositories.")
            && essence.ends_with("+json"))
}

/// The defaults of every non-core field of a repository of `rclass` and `pkg`.
/// This is also the whitelist of storable fields.
pub fn defaults(rclass: RClass, pkg: &PackageType) -> Map<String, Value> {
    let mut m = json!({
        "notes": "",
        "includesPattern": "**/*",
        "excludesPattern": "",
        "repoLayoutRef": pkg.default_layout(),
        "blackedOut": false,
        "xrayIndex": false,
        "priorityResolution": false,
        "signedUrlTtl": 90,
        "dockerApiVersion": "V2",
        "blockPushingSchema1": true,
        "cdnRedirect": false,
        "downloadRedirect": false,
        "enableNormalizedVersion": false,
        "forceNonDuplicateChart": false,
        "forceMetadataNameVersion": false,
        "environments": [],
        "projectKey": null,
    });
    let extra = match rclass {
        RClass::Local | RClass::Federated => json!({
            "checksumPolicyType": "client-checksums",
            "handleReleases": true,
            "handleSnapshots": true,
            "maxUniqueSnapshots": 0,
            "maxUniqueTags": 0,
            "snapshotVersionBehavior": "unique",
            "suppressPomConsistencyChecks": false,
            "archiveBrowsingEnabled": false,
            "calculateYumMetadata": false,
            "yumRootDepth": 0,
            "enableFileListsIndexing": false,
            "dockerTagRetention": 1,
            "terraformType": "MODULE",
            "encryptStates": true,
            "disableProxy": false,
        }),
        RClass::Remote => {
            let docker = pkg.is_docker_family();
            // A Maven-family remote reports `handleSnapshots: false`
            // (formats::types::overlay_defaults, JVM-008, REQ-AF-REPOS-040);
            // other remotes keep the original's `true`.
            let mut r = json!({
                "handleReleases": true,
                "handleSnapshots": true,
                "maxUniqueSnapshots": 0,
                "suppressPomConsistencyChecks": false,
                "remoteRepoChecksumPolicyType": "generate-if-absent",
                "hardFail": false,
                "offline": false,
                "storeArtifactsLocally": true,
                "socketTimeoutMillis": 15000,
                "localAddress": "",
                "retrievalCachePeriodSecs": if docker { 21600 } else { 7200 },
                "metadataRetrievalTimeoutSecs": 60,
                "missedRetrievalCachePeriodSecs": 1800,
                "assumedOfflinePeriodSecs": 300,
                "unusedArtifactsCleanupPeriodHours": 0,
                "archiveBrowsingEnabled": false,
                "fetchJarsEagerly": false,
                "fetchSourcesEagerly": false,
                "rejectInvalidJars": false,
                "shareConfiguration": false,
                "synchronizeProperties": false,
                "listRemoteFolderItems": false,
                "allowAnyHostAuth": false,
                "enableCookieManagement": false,
                "enableTokenAuthentication": docker,
                "propagateQueryParams": false,
                "blockMismatchingMimeTypes": false,
                "bypassHeadRequests": false,
                "disableUrlNormalization": false,
                "disableProxy": false,
                "externalDependenciesEnabled": false,
                "contentSynchronisation": crate::compat::formats::smart::default_block(),
            });
            if pkg.name == "pypi" {
                r["pyPIRegistryUrl"] = json!("https://pypi.org");
                r["pyPIRepositorySuffix"] = json!("simple");
            }
            r
        }
        RClass::Virtual => json!({
            "hideUnauthorizedResources": false,
            "artifactoryRequestsCanRetrieveRemoteArtifacts": false,
            "resolveDockerTagsByTimestamp": false,
            "externalDependenciesEnabled": false,
            "forceMavenAuthentication": false,
            "keyPair": "",
            "pomRepositoryReferencesCleanupPolicy": "discard_active_reference",
            "virtualRetrievalCachePeriodSecs": 7200,
        }),
    };
    if let (Value::Object(base), Value::Object(extra)) = (&mut m, extra) {
        base.extend(extra);
    }
    let mut map = match m {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    crate::compat::formats::types::overlay_defaults(rclass, pkg, &mut map);
    super::config_extra::extend_defaults(&mut map, rclass, pkg);
    map
}

fn json_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// The upstream the fork's proxy fetches from for a remote declared with
/// `url` (REQ-PYPI-029/032). A PyPI remote reads its index and JSON API from
/// `pyPIRegistryUrl` while `url` only hosts the files
/// (`https://files.pythonhosted.org`); the fork's proxy fetches both from one
/// upstream and follows the absolute file links the index carries, so it is
/// pointed at the registry. A registry is taken from the stored config, or
/// Artifactory's `https://pypi.org` default when `url` is the PyPI file host.
/// A NuGet remote with a `v3FeedUrl` fetches from that feed, so its
/// declared `url` is kept and read back unchanged (REQ-TF-102: the provider
/// sends `v3FeedUrl` by default). The `url` + `feedContextPath` upstream of
/// one without is left to the NuGet create hook (`formats::lang::nuget`).
/// Every other remote fetches from `url` itself.
pub fn fetch_upstream(pkg: &PackageType, url: &str, config: &Map<String, Value>) -> String {
    if pkg.name == "nuget" {
        return config
            .get("v3FeedUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v3| !v3.is_empty())
            .unwrap_or(url)
            .to_string();
    }
    if pkg.name != "pypi" {
        return url.to_string();
    }
    let registry = config
        .get("pyPIRegistryUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|r| !r.is_empty());
    match registry {
        Some(r) => r.trim_end_matches('/').to_string(),
        None if is_pypi_file_host(url) => "https://pypi.org".to_string(),
        None => url.to_string(),
    }
}

/// Docker Hub's token service.
pub const DOCKER_HUB_TOKEN_REALM: &str = "https://auth.docker.io";

/// Cross-origin token realms a remote trusts with its upstream credentials
/// (REQ-PROXY-004). Docker Hub answers `registry-1.docker.io` pulls with a
/// Bearer challenge whose realm is `auth.docker.io`; Artifactory sends the
/// remote's credentials there, so wrong ones fail the pull. The fork only
/// forwards credentials to a cross-origin realm its repository lists in
/// `oci_trusted_bearer_realms` (#3591), so a Docker Hub remote created
/// through this API lists Docker Hub's realm. Every other upstream: none.
pub fn trusted_token_realms(pkg: &PackageType, upstream: &str) -> Vec<String> {
    let host = reqwest::Url::parse(upstream)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
    let docker_hub = matches!(
        host.as_deref(),
        Some("registry-1.docker.io" | "index.docker.io" | "docker.io" | "registry.hub.docker.com")
    );
    if pkg.is_docker_family() && docker_hub {
        vec![DOCKER_HUB_TOKEN_REALM.to_string()]
    } else {
        Vec::new()
    }
}

fn is_pypi_file_host(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| h == "files.pythonhosted.org")
}

/// Apply the non-core fields of a create/update `body` onto `stored`.
///
/// Unknown fields are dropped (REQ-REPOS-015). A known field must have the
/// JSON type of its default (400 otherwise); `null` resets it to the default.
/// `excludesPattern` blank becomes `""` and `includesPattern` null `**/*`
/// (DEEP-REPO-002); `repoLayoutRef` must name a known layout and is stored
/// canonically.
pub fn apply_fields(
    stored: &mut Map<String, Value>,
    body: &Map<String, Value>,
    rclass: RClass,
    pkg: &PackageType,
) -> Result<(), String> {
    let template = defaults(rclass, pkg);
    for (field, value) in body {
        if CORE_FIELDS.contains(&field.as_str()) {
            continue;
        }
        let default = template.get(field);
        if default.is_none()
            && !OPTIONAL_FIELDS.contains(&field.as_str())
            && !super::config_extra::is_optional(field)
            && !super::type_fields::is_type_field(field)
        {
            continue;
        }
        if field == NPM_LATEST_HIGHEST_FIELD {
            if !has_npm_latest_field(rclass, pkg) {
                continue;
            }
            if !value.is_null() && !value.is_boolean() {
                return Err(format!("Invalid value for '{field}': expected a boolean"));
            }
        }
        if value.is_null() {
            stored.remove(field);
            continue;
        }
        if let Some(d) = default.filter(|d| !d.is_null()) {
            if json_kind(d) != json_kind(value) {
                return Err(format!(
                    "Invalid value for '{field}': expected a {}",
                    json_kind(d)
                ));
            }
        }
        let value = match field.as_str() {
            "repoLayoutRef" | "remoteRepoLayoutRef" => {
                let name = value.as_str().unwrap_or_default().trim();
                if name.is_empty() {
                    stored.remove(field);
                    continue;
                }
                match crate::compat::formats::layouts::canonical(name) {
                    Some(l) => json!(l),
                    None => return Err(format!("Unknown repository layout '{name}'")),
                }
            }
            "excludesPattern" if value.as_str().is_some_and(|s| s.trim().is_empty()) => {
                json!("")
            }
            _ => value.clone(),
        };
        stored.insert(field.clone(), value);
    }
    super::config_extra::normalize(stored, rclass, pkg)?;
    if rclass == RClass::Remote {
        let effective = |f: &str| {
            stored
                .get(f)
                .or_else(|| template.get(f))
                .and_then(Value::as_i64)
                .unwrap_or(0)
        };
        let retrieval = effective("retrievalCachePeriodSecs");
        let timeout = effective("metadataRetrievalTimeoutSecs");
        if retrieval < timeout {
            return Err(format!(
                "retrievalCachePeriodSecs ({retrieval}) must not be lower than \
                 metadataRetrievalTimeoutSecs ({timeout})"
            ));
        }
    }
    Ok(())
}

/// Everything a config read needs about one repository.
#[derive(Debug, Clone)]
pub struct RepoView {
    pub key: String,
    pub rclass: RClass,
    pub package_type: PackageType,
    pub description: Option<String>,
    pub url: Option<String>,
    /// Upstream username (remote only).
    pub username: Option<String>,
    /// Whether upstream credentials are stored (remote only).
    pub has_password: bool,
    /// Member keys in resolution order (virtual only).
    pub members: Vec<String>,
    /// Stored non-core fields.
    pub config: Map<String, Value>,
}

impl RepoView {
    /// The declared upstream `url` as a read may show it: any
    /// `user:pass@` userinfo is stripped, as the native API does (#4452).
    /// Credentials stay write-only; [`RepoView::url`] keeps the stored form
    /// so an update that omits `url` does not lose them.
    pub fn public_url(&self) -> String {
        self.url
            .as_deref()
            .map(|u| crate::services::proxy_service::strip_url_userinfo(u).0)
            .unwrap_or_default()
    }

    /// R28: what a caller who is not an instance-wide admin may see. The
    /// upstream `username` is dropped (the native API only says whether
    /// credentials are configured, which the redacted password still does)
    /// and a virtual lists only the members `readable` admits.
    pub fn confine_to_reader(&mut self, readable: impl Fn(&str) -> bool) {
        self.username = None;
        self.members.retain(|k| readable(k));
    }

    /// Whether this is a federated repository: a local one with `members`
    /// (plan 11.1, [`crate::compat::federation::members`]).
    pub fn is_federated(&self) -> bool {
        self.rclass == RClass::Local
            && crate::compat::federation::members::is_federated_config(&self.config)
    }

    /// The `rclass` a read shows.
    pub fn rclass_name(&self) -> &'static str {
        if self.is_federated() {
            crate::compat::federation::members::RCLASS
        } else {
            self.rclass.as_str()
        }
    }

    /// The `type` of a list entry.
    pub fn list_type_name(&self) -> &'static str {
        if self.is_federated() {
            crate::compat::federation::members::LIST_TYPE
        } else {
            self.rclass.list_type()
        }
    }

    /// The config document of `GET api/repositories/<key>`: defaults,
    /// overlaid by the stored fields, overlaid by the core fields.
    pub fn render(&self) -> Value {
        let mut doc = defaults(self.rclass, &self.package_type);
        doc.extend(self.config.clone());
        doc.insert("key".into(), json!(self.key));
        doc.insert("rclass".into(), json!(self.rclass_name()));
        doc.insert("packageType".into(), json!(self.package_type.name));
        doc.insert(
            "description".into(),
            json!(self.description.clone().unwrap_or_default()),
        );
        match self.rclass {
            RClass::Remote => {
                doc.insert("url".into(), json!(self.public_url()));
                doc.insert(
                    "username".into(),
                    json!(self.username.clone().unwrap_or_default()),
                );
                let password = if self.has_password {
                    REDACTED_PASSWORD
                } else {
                    ""
                };
                doc.insert("password".into(), json!(password));
                let sync = crate::compat::formats::smart::FIELD;
                let block =
                    crate::compat::formats::smart::read_back(doc.get(sync), self.has_password);
                doc.insert(sync.into(), block);
            }
            RClass::Virtual => {
                doc.insert("repositories".into(), json!(self.members));
            }
            RClass::Local | RClass::Federated => {}
        }
        if has_npm_latest_field(self.rclass, &self.package_type) {
            doc.entry(NPM_LATEST_HIGHEST_FIELD)
                .or_insert(Value::Bool(false));
        }
        crate::compat::later::repo_rules::decorate(self.rclass, &self.package_type, &mut doc); // H7
        Value::Object(doc)
    }

    /// The entry of `GET api/repositories` (REQ-REPOS-019): `url` is the
    /// upstream of a remote and `<base>/artifactory/<key>` otherwise.
    pub fn list_entry(&self, artifactory_base: &str) -> Value {
        let url = match self.rclass {
            RClass::Remote => self.public_url(),
            _ => format!("{artifactory_base}/{}", self.key),
        };
        json!({
            "key": self.key,
            "type": self.list_type_name(),
            "description": self.description.clone().unwrap_or_default(),
            "url": url,
            "packageType": self.package_type.display,
        })
    }
}

/// Parsed `limit` / `offset` of the repository list (REQ-REPOS-021).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub limit: usize,
    pub offset: usize,
}

/// Validate the list pagination parameters: `offset` needs `limit`, `limit`
/// is 1..=1000, `offset` >= 0. `Ok(None)` means "no pagination".
pub fn parse_page(limit: Option<&str>, offset: Option<&str>) -> Result<Option<Page>, String> {
    let Some(limit) = limit else {
        return match offset {
            Some(_) => Err("offset requires limit".to_string()),
            None => Ok(None),
        };
    };
    let limit: usize = limit
        .trim()
        .parse()
        .ok()
        .filter(|n| (1..=1000).contains(n))
        .ok_or_else(|| "limit must be between 1 and 1000".to_string())?;
    let offset: usize = match offset {
        None => 0,
        Some(o) => o
            .trim()
            .parse()
            .map_err(|_| "offset must be a non-negative integer".to_string())?,
    };
    Ok(Some(Page { limit, offset }))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str) -> PackageType {
        PackageType::parse(name).unwrap()
    }

    #[test]
    fn rclass_round_trips_and_staging_is_local() {
        for c in [RClass::Local, RClass::Remote, RClass::Virtual] {
            assert_eq!(RClass::parse(c.as_str()), Some(c));
            assert_eq!(RClass::of(&c.repo_type()), c);
        }
        assert_eq!(RClass::parse("LOCAL"), Some(RClass::Local));
        assert_eq!(RClass::parse("federated"), Some(RClass::Federated));
        assert_eq!(RClass::parse("bogus"), None);
        assert_eq!(RClass::Federated.list_type(), "FEDERATED");
        assert_eq!(RClass::Federated.repo_type(), RepositoryType::Local);
        assert_eq!(RClass::of(&RepositoryType::Staging), RClass::Local);
        assert_eq!(RClass::Virtual.list_type(), "VIRTUAL");
    }

    /// R34: highest-wins npm `latest` is an explicit field. A compat create
    /// of an npm virtual turns it on unless the body says otherwise; an
    /// update never adds it; other repositories drop it; a read shows it.
    #[test]
    fn npm_latest_highest_is_an_explicit_virtual_npm_field() {
        let f = NPM_LATEST_HIGHEST_FIELD;
        let npm = pkg("npm");
        let empty = Map::new();

        let mut created = Map::new();
        apply_fields(&mut created, &empty, RClass::Virtual, &npm).unwrap();
        set_create_defaults(&mut created, RClass::Virtual, &npm);
        assert_eq!(created.get(f), Some(&json!(true)));

        let off = json!({ f: false }).as_object().unwrap().clone();
        let mut created_off = Map::new();
        apply_fields(&mut created_off, &off, RClass::Virtual, &npm).unwrap();
        set_create_defaults(&mut created_off, RClass::Virtual, &npm);
        assert_eq!(created_off.get(f), Some(&json!(false)));

        // A compat update of a native virtual: no default is added.
        let mut updated = Map::new();
        let desc = json!({ "description": "x" }).as_object().unwrap().clone();
        apply_fields(&mut updated, &desc, RClass::Virtual, &npm).unwrap();
        assert!(!updated.contains_key(f));

        // Not an npm virtual: dropped, and no create default.
        for (rclass, p) in [
            (RClass::Local, pkg("npm")),
            (RClass::Remote, pkg("npm")),
            (RClass::Virtual, pkg("maven")),
        ] {
            let on = json!({ f: true }).as_object().unwrap().clone();
            let mut m = Map::new();
            apply_fields(&mut m, &on, rclass, &p).unwrap();
            set_create_defaults(&mut m, rclass, &p);
            assert!(!m.contains_key(f), "{rclass:?} {}", p.name);
        }

        let bad = json!({ f: "yes" }).as_object().unwrap().clone();
        assert!(apply_fields(&mut Map::new(), &bad, RClass::Virtual, &npm).is_err());

        let view = |config: Map<String, Value>| RepoView {
            key: "v".into(),
            rclass: RClass::Virtual,
            package_type: pkg("npm"),
            description: None,
            url: None,
            username: None,
            has_password: false,
            members: vec![],
            config,
        };
        assert_eq!(view(Map::new()).render()[f], json!(false));
        assert_eq!(view(created).render()[f], json!(true));
    }

    #[test]
    fn package_types_map_onto_fork_formats() {
        assert_eq!(pkg("Generic").format, RepositoryFormat::Generic);
        assert_eq!(pkg("oci").format, RepositoryFormat::Docker);
        assert_eq!(pkg("helmoci").format, RepositoryFormat::HelmOci);
        assert!(PackageType::parse("nosuch").is_none());
        assert_eq!(pkg("nimmodel").format, RepositoryFormat::Huggingface);
        assert_eq!(pkg("terraformbackend").format, RepositoryFormat::Terraform);
        assert_eq!(
            PackageType::of(&RepositoryFormat::Huggingface).name,
            "huggingfaceml"
        );
        // the first entry wins on the way back
        assert_eq!(PackageType::of(&RepositoryFormat::Docker).name, "docker");
        assert_eq!(PackageType::of(&RepositoryFormat::Rpm).name, "rpm");
        // release-bundle repositories are generic underneath, generic stays first
        assert_eq!(pkg("releasebundles").format, RepositoryFormat::Generic);
        assert_eq!(pkg("releasebundles").display, "ReleaseBundles");
        assert_eq!(PackageType::of(&RepositoryFormat::Generic).name, "generic");
        // a fork format without an Artifactory name keeps its own key
        // tf wave types: aliases, and the earlier row keeps winning on the way back
        assert_eq!(pkg("terraform_provider").name, "terraform");
        assert_eq!(pkg("terraform_module").name, "terraform");
        // `bazel` is the formats wave's generic alias (LANG-003), not bazelmodules
        assert_eq!(pkg("bazel").name, "generic");
        assert_eq!(pkg("nix").format, RepositoryFormat::Generic);
        // `ivy` is served by the formats wave's sbt/ivy handler (JVM-003)
        assert_eq!(pkg("ivy").format, RepositoryFormat::Sbt);
        assert_eq!(pkg("machinelearning").format, RepositoryFormat::Mlmodel);
        // release-bundle repositories are generic underneath, generic stays first
        assert_eq!(pkg("releasebundles").format, RepositoryFormat::Generic);
        assert_eq!(pkg("releasebundles").display, "ReleaseBundles");
        assert_eq!(PackageType::of(&RepositoryFormat::Generic).name, "generic");
        assert_eq!(PackageType::of(&RepositoryFormat::Maven).name, "maven");
        assert_eq!(
            PackageType::of(&RepositoryFormat::Terraform).name,
            "terraform"
        );
        assert_eq!(pkg("ivy").default_layout(), "ivy-default");
        assert_eq!(pkg("rpm").display, "YUM");
        assert_eq!(pkg("yum").display, "YUM");
        let wasm = PackageType::of(&RepositoryFormat::WasmOci);
        assert_eq!(wasm.name, RepositoryFormat::WasmOci.as_key());
    }

    #[test]
    fn generic_virtuals_mix_types_others_do_not() {
        assert!(pkg("generic").accepts_member(&RepositoryFormat::Npm));
        assert!(pkg("npm").accepts_member(&RepositoryFormat::Npm));
        assert!(!pkg("npm").accepts_member(&RepositoryFormat::Generic));
    }

    #[test]
    fn key_syntax() {
        let g = pkg("generic");
        assert!(validate_key("a.b_c-1", RClass::Local, &g).is_ok());
        assert!(validate_key("1abc", RClass::Local, &g).is_ok());
        for bad in ["", ".", "..", "a b", "a@b", "a/b", "a:b", "x-cache"] {
            assert!(validate_key(bad, RClass::Local, &g).is_err(), "{bad}");
        }
        assert!(validate_key("jfrog-system-reserved-x", RClass::Local, &g).is_err());
        assert!(validate_key(&"k".repeat(64), RClass::Local, &g).is_ok());
        assert!(validate_key(&"k".repeat(65), RClass::Virtual, &g).is_err());
        assert!(validate_key(&"k".repeat(58), RClass::Remote, &g).is_ok());
        assert!(validate_key(&"k".repeat(59), RClass::Remote, &g).is_err());
        assert!(validate_key("Mixed", RClass::Local, &pkg("docker")).is_err());
        assert!(validate_key("Mixed", RClass::Local, &g).is_ok());
    }

    #[test]
    fn remote_urls_must_be_absolute_http() {
        assert!(validate_url("https://repo1.maven.org/maven2/").is_ok());
        assert!(validate_url("http://127.0.0.1:8080/artifactory/x/").is_ok());
        assert!(validate_url("not a url").is_err());
        assert!(validate_url("ftp://host/x").is_err());
    }

    #[test]
    fn content_types() {
        assert!(is_json_content_type(None));
        assert!(is_json_content_type(Some(
            "application/json; charset=utf-8"
        )));
        assert!(is_json_content_type(Some(
            "application/vnd.org.jfrog.artifactory.repositories.LocalRepositoryConfiguration+json"
        )));
        assert!(!is_json_content_type(Some("text/plain")));
        assert!(!is_json_content_type(Some(
            "application/x-www-form-urlencoded"
        )));
    }

    #[test]
    fn defaults_per_class_and_type() {
        let l = defaults(RClass::Local, &pkg("maven"));
        assert_eq!(l["snapshotVersionBehavior"], "unique");
        assert_eq!(l["checksumPolicyType"], "client-checksums");
        assert_eq!(l["repoLayoutRef"], "maven-2-default");
        assert_eq!(l["dockerTagRetention"], 1);
        let r = defaults(RClass::Remote, &pkg("docker"));
        assert_eq!(r["retrievalCachePeriodSecs"], 21600);
        assert_eq!(r["enableTokenAuthentication"], true);
        let r = defaults(RClass::Remote, &pkg("pypi"));
        assert_eq!(r["retrievalCachePeriodSecs"], 7200);
        assert_eq!(r["enableTokenAuthentication"], false);
        assert_eq!(r["pyPIRepositorySuffix"], "simple");
        assert_eq!(r["archiveBrowsingEnabled"], false);
        let v = defaults(RClass::Virtual, &pkg("generic"));
        assert_eq!(v["virtualRetrievalCachePeriodSecs"], 7200);
        assert!(v.get("defaultDeploymentRepo").is_none());
        assert!(v.get("handleReleases").is_none());
    }

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn apply_fields_drops_unknown_and_core_and_checks_types() {
        let g = pkg("generic");
        let mut stored = Map::new();
        apply_fields(
            &mut stored,
            &obj(json!({
                "key": "k", "description": "d", "notes": "n",
                "epUnknownField": {"a": 1}, "blackedOut": true,
                "defaultDeploymentRepo": "x"
            })),
            RClass::Local,
            &g,
        )
        .unwrap();
        assert_eq!(
            Value::Object(stored.clone()),
            json!({"notes": "n", "blackedOut": true, "defaultDeploymentRepo": "x"})
        );
        let err = apply_fields(
            &mut stored,
            &obj(json!({"blackedOut": "yes"})),
            RClass::Local,
            &g,
        );
        assert!(err.unwrap_err().contains("blackedOut"));
        apply_fields(&mut stored, &obj(json!({"notes": null})), RClass::Local, &g).unwrap();
        assert!(!stored.contains_key("notes"));
    }

    #[test]
    fn apply_fields_normalises_patterns_and_layouts() {
        let g = pkg("generic");
        let mut stored = Map::new();
        apply_fields(
            &mut stored,
            &obj(json!({"excludesPattern": "  ", "repoLayoutRef": "Maven-2-Default"})),
            RClass::Local,
            &g,
        )
        .unwrap();
        assert_eq!(stored["excludesPattern"], "");
        assert_eq!(stored["repoLayoutRef"], "maven-2-default");
        assert!(apply_fields(
            &mut stored,
            &obj(json!({"repoLayoutRef": "nosuch-layout"})),
            RClass::Local,
            &g
        )
        .is_err());
    }

    #[test]
    fn remote_cache_and_presentation_keys_round_trip() {
        let sent = obj(json!({
            "retrievalCachePeriodSecs": 111, "missedRetrievalCachePeriodSecs": 222,
            "storeArtifactsLocally": false, "blockMismatchingMimeTypes": true,
            "mismatchingMimeTypesOverrideList": "text/html",
            "remoteRepoLayoutRef": "simple-default", "repoLayoutRef": "maven-2-default",
            "priorityResolution": true,
        }));
        let mut stored = Map::new();
        apply_fields(&mut stored, &sent, RClass::Remote, &pkg("generic")).unwrap();
        for (k, v) in &sent {
            assert_eq!(stored.get(k), Some(v), "{k}");
        }
        let docker = obj(json!({
            "externalDependenciesEnabled": true,
            "externalDependenciesPatterns": ["**/mcr.microsoft.com/**"],
        }));
        let mut d = Map::new();
        apply_fields(&mut d, &docker, RClass::Remote, &pkg("docker")).unwrap();
        assert_eq!(d["externalDependenciesEnabled"], true);
        assert_eq!(
            d["externalDependenciesPatterns"],
            json!(["**/mcr.microsoft.com/**"])
        );
    }

    #[test]
    fn remote_retrieval_period_is_not_below_metadata_timeout() {
        let g = pkg("generic");
        let mut stored = Map::new();
        let err = apply_fields(
            &mut stored,
            &obj(json!({"retrievalCachePeriodSecs": 30})),
            RClass::Remote,
            &g,
        )
        .unwrap_err();
        assert!(
            err.contains("retrievalCachePeriodSecs")
                && err.contains("metadataRetrievalTimeoutSecs")
        );
        let mut stored = Map::new();
        apply_fields(
            &mut stored,
            &obj(json!({"retrievalCachePeriodSecs": 30, "metadataRetrievalTimeoutSecs": 10})),
            RClass::Remote,
            &g,
        )
        .unwrap();
    }

    fn view(rclass: RClass) -> RepoView {
        RepoView {
            key: "k".into(),
            rclass,
            package_type: pkg("generic"),
            description: None,
            url: Some("https://up/".into()),
            username: Some("u".into()),
            has_password: true,
            members: vec!["b".into(), "a".into()],
            config: obj(json!({"notes": "n"})),
        }
    }

    #[test]
    fn a_reader_sees_no_username_and_only_readable_members() {
        let mut remote = view(RClass::Remote);
        remote.confine_to_reader(|_| true);
        let doc = remote.render();
        assert_eq!(doc["username"], "");
        assert_eq!(doc["password"], REDACTED_PASSWORD);
        let mut virt = view(RClass::Virtual);
        virt.confine_to_reader(|k| k == "a");
        assert_eq!(virt.render()["repositories"], json!(["a"]));
    }

    #[test]
    fn a_local_with_members_renders_as_federated() {
        let mut v = view(RClass::Local);
        assert_eq!(v.render()["rclass"], "local");
        v.config.insert(
            "members".into(),
            json!([{"url": "http://h/artifactory/k", "enabled": true}]),
        );
        assert!(v.is_federated());
        let doc = v.render();
        assert_eq!(doc["rclass"], "federated");
        assert_eq!(doc["members"][0]["enabled"], true);
        assert_eq!(v.list_entry("http://h/artifactory")["type"], "FEDERATED");
        let mut remote = view(RClass::Remote);
        remote.config.insert("members".into(), json!([]));
        assert_eq!(remote.rclass_name(), "remote");
        assert_eq!(remote.list_type_name(), "REMOTE");
    }

    #[test]
    fn render_overlays_defaults_config_and_core_fields() {
        let local = view(RClass::Local).render();
        assert_eq!(local["key"], "k");
        assert_eq!(local["rclass"], "local");
        assert_eq!(local["packageType"], "generic");
        assert_eq!(local["description"], "");
        assert_eq!(local["notes"], "n");
        assert_eq!(local["includesPattern"], "**/*");
        assert!(local.get("url").is_none() && local.get("repositories").is_none());

        let remote = view(RClass::Remote).render();
        assert_eq!(remote["url"], "https://up/");
        assert_eq!(remote["username"], "u");
        assert_eq!(remote["password"], REDACTED_PASSWORD);
        let mut v = view(RClass::Remote);
        v.has_password = false;
        assert_eq!(v.render()["password"], "");

        let virt = view(RClass::Virtual).render();
        assert_eq!(virt["repositories"], json!(["b", "a"]));
    }

    #[test]
    fn list_entries() {
        let e = view(RClass::Local).list_entry("http://h/artifactory");
        assert_eq!(
            e,
            json!({"key":"k","type":"LOCAL","description":"","url":"http://h/artifactory/k","packageType":"Generic"})
        );
        assert_eq!(
            view(RClass::Remote).list_entry("http://h/artifactory")["url"],
            "https://up/"
        );
    }

    #[test]
    fn remote_url_userinfo_is_never_read_back() {
        let mut v = view(RClass::Remote);
        v.url = Some("https://u:p@host/".into());
        assert_eq!(v.render()["url"], "https://host/");
        assert_eq!(v.list_entry("http://h/artifactory")["url"], "https://host/");
        for doc in [v.render(), v.list_entry("http://h/artifactory")] {
            let text = doc.to_string();
            assert!(!text.contains("u:p@") && !text.contains(":p@"), "{text}");
        }
        v.url = Some("https://onlyuser@host/path".into());
        assert_eq!(v.render()["url"], "https://host/path");
        // The stored form is kept for updates that omit `url`.
        assert_eq!(v.url.as_deref(), Some("https://onlyuser@host/path"));
        v.url = None;
        assert_eq!(v.render()["url"], "");
    }

    #[test]
    fn pagination() {
        assert_eq!(parse_page(None, None), Ok(None));
        assert_eq!(
            parse_page(Some("1"), Some("1")),
            Ok(Some(Page {
                limit: 1,
                offset: 1
            }))
        );
        assert_eq!(
            parse_page(Some("5"), None),
            Ok(Some(Page {
                limit: 5,
                offset: 0
            }))
        );
        assert!(parse_page(None, Some("1")).is_err());
        assert!(parse_page(Some("0"), None).is_err());
        assert!(parse_page(Some("1001"), None).is_err());
        assert!(parse_page(Some("1"), Some("-1")).is_err());
    }

    #[test]
    fn docker_hub_remotes_trust_the_hub_token_realm() {
        let hub = vec![DOCKER_HUB_TOKEN_REALM.to_string()];
        assert_eq!(
            trusted_token_realms(&pkg("docker"), "https://registry-1.docker.io/"),
            hub
        );
        assert_eq!(
            trusted_token_realms(&pkg("docker"), "https://Index.Docker.io"),
            hub
        );
        assert!(trusted_token_realms(&pkg("docker"), "https://quay.io/").is_empty());
        assert!(trusted_token_realms(&pkg("generic"), "https://registry-1.docker.io/").is_empty());
        assert!(trusted_token_realms(&pkg("docker"), "not a url").is_empty());
    }

    #[test]
    fn pypi_remotes_fetch_from_the_registry() {
        let pypi = PackageType::parse("pypi").unwrap();
        let npm = PackageType::parse("npm").unwrap();
        let files = "https://files.pythonhosted.org";
        let mut cfg = Map::new();
        assert_eq!(fetch_upstream(&pypi, files, &cfg), "https://pypi.org");
        assert_eq!(
            fetch_upstream(&pypi, "https://devpi.example/root/pypi", &cfg),
            "https://devpi.example/root/pypi"
        );
        cfg.insert("pyPIRegistryUrl".into(), json!("https://mirror.example/"));
        assert_eq!(fetch_upstream(&pypi, files, &cfg), "https://mirror.example");
        cfg.insert("pyPIRegistryUrl".into(), json!("  "));
        assert_eq!(fetch_upstream(&pypi, files, &cfg), "https://pypi.org");
        assert_eq!(
            fetch_upstream(&npm, "https://registry.npmjs.org", &cfg),
            "https://registry.npmjs.org"
        );
    }

    #[test]
    fn a_nuget_remote_fetches_from_its_feed_and_keeps_its_url() {
        let nuget = PackageType::parse("nuget").unwrap();
        let cfg = |v: Value| v.as_object().cloned().unwrap();
        let v3 = "https://api.nuget.org/v3/index.json";
        assert_eq!(
            fetch_upstream(
                &nuget,
                "https://www.nuget.org",
                &cfg(json!({"v3FeedUrl": v3}))
            ),
            v3
        );
        assert_eq!(
            fetch_upstream(
                &nuget,
                "https://www.nuget.org/",
                &cfg(json!({"feedContextPath": "api/v2", "v3FeedUrl": ""}))
            ),
            "https://www.nuget.org/"
        );
        assert_eq!(
            fetch_upstream(
                &nuget,
                "https://feed.example/v3/index.json",
                &cfg(json!({}))
            ),
            "https://feed.example/v3/index.json"
        );
    }
}
