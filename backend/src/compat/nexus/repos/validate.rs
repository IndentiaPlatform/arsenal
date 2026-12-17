//! Validation of the repository create/update models (N2.1,
//! REQ-NEXUS-REPOS-005, 006, 007, 010, 018, 019, 037 and the per-format
//! rules of 101..126).
//!
//! Nexus validates a request in three stages, and so does [`validate`]:
//!
//! 1. Jackson: a value that does not fit its type (an enum constant, the
//!    `HostedStorageAttributes` constructor) → the first such error alone;
//! 2. bean validation: every `@NotNull`/`@NotEmpty`/range/pattern violation
//!    reported together;
//! 3. facet configuration: business-rule errors (`Failed to validate
//!    facets; 1 failure\n...`).
//!
//! The checks needing the database (name clash, port clash, blob store,
//! SSRF) run in the handlers after these.

use axum::http::StatusCode;
use serde_json::{Map, Value};

use crate::compat::nexus::error::{NexusError, NexusResult, ValidationEntry};
use crate::compat::nexus::json::{construct_error, enum_error, Violations};

use super::formats::{NexusFormat, NexusType};

/// Which endpoint the ids name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Create,
    Update,
}

impl Op {
    fn method(self) -> &'static str {
        match self {
            Op::Create => "createRepository",
            Op::Update => "updateRepository",
        }
    }

    /// Prefix of the request-model fields (`createRepository.arg0`).
    pub fn arg(self) -> String {
        format!("{}.arg0", self.method())
    }

    /// Prefix of the per-format required blocks (`createRepository.request`).
    fn request(self) -> String {
        format!("{}.request", self.method())
    }
}

pub const NAME_TEMPLATE: &str = "{org.sonatype.nexus.validation.constraint.name}";
pub const PORT_TEMPLATE: &str = "{org.sonatype.nexus.validation.constraint.portnumber}";
pub const SUBDOMAIN_MESSAGE: &str = "Subdomain field must be a minimum of 1 and maximum of 63 characters (letters, numbers, and dashes) and must start with a letter and end with a letter or digit";
const URI_MESSAGE: &str =
    "URI should be in the format 'scheme:[//authority][/path][?query][#fragment]'";
const URL_MESSAGE: &str = "URL should be in the format 'http://www.example.com'";
const HOSTED_STORAGE: &str = "org.sonatype.nexus.repository.rest.api.model.HostedStorageAttributes";
const WRITE_POLICIES: &[&str] = &["ALLOW", "ALLOW_ONCE", "DENY"];
const DISPOSITION_CLASS: &str = "org.sonatype.nexus.repository.raw.ContentDisposition";
const DISPOSITIONS: &[&str] = &["INLINE", "ATTACHMENT"];
const NUGET_VERSION_CLASS: &str = "com.sonatype.nexus.repository.nuget.NugetVersion";
const NUGET_VERSIONS: &[&str] = &["V2", "V3"];
const INDEX_TYPE_CLASS: &str =
    "com.sonatype.nexus.repository.docker.internal.DockerProxyFacetSupport$Config$IndexType";
const INDEX_TYPES: &[&str] = &["CUSTOM", "HUB", "REGISTRY"];
const AUTH_TYPES: &[&str] = &["username", "ntlm", "bearerToken"];
const COSIGN_CLASS: &str = "org.sonatype.nexus.repository.docker.cosign.CosignEnforcement";
const COSIGN_ENFORCEMENTS: &[&str] = &["KEYLESS", "NONE"];
const DEPLOY_POLICY_CLASS: &str = "org.sonatype.nexus.repository.yum.internal.DeployPolicy";
const DEPLOY_POLICIES: &[&str] = &["STRICT", "PERMISSIVE"];
const FIREWALL_MESSAGE: &str = "Firewall Server must be enabled.";
const WRITABLE_MEMBER_MESSAGE: &str = "Deploying to groups is a PRO-licensed feature. See https://links.sonatype.com/product-nexus-repository";
const PORTS_DIFFERENT: &str = "HTTP and HTTPs ports must be different";
const PATH_ENABLED_MESSAGE: &str =
    "When pathEnabled is true, subdomain, httpPort, and httpsPort are not allowed to be set.";
const KEYLESS_MESSAGE: &str =
    "Cosign keyless enforcement is not yet available; choose NONE until a real verifier is shipped.";
const ECR_KEY_MESSAGE: &str = "Invalid accessKeyId in ECR auth configuration";
const PGP_HEADER: &str = "-----BEGIN PGP PRIVATE KEY BLOCK-----";

/// Nexus's repository name rule: letters, digits, `-`, `_`, `.`, not
/// starting with `_` or `.`.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() || c == '-' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The docker/oci connector subdomain rule.
pub fn valid_subdomain(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=63).contains(&b.len())
        && b[0].is_ascii_alphabetic()
        && b[b.len() - 1].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
}

fn present<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    m.get(key).filter(|v| !v.is_null())
}

fn obj<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a Map<String, Value>> {
    m.get(key).and_then(Value::as_object)
}

/// The connector block of a docker-like format (`docker` / `oci`).
pub fn connector_block(format: &str) -> Option<&'static str> {
    match format {
        "docker" => Some("docker"),
        "oci" => Some("oci"),
        _ => None,
    }
}

/// The blocks a format/type requires (bean `@NotNull`), beyond the common
/// ones.
fn required_blocks(format: &str, kind: NexusType) -> Vec<&'static str> {
    use NexusType::*;
    let mut out = Vec::new();
    if kind == Proxy {
        out.extend(["proxy", "negativeCache", "httpClient"]);
    }
    if kind == Group {
        out.push("group");
    }
    match (format, kind) {
        ("apt", Hosted) => out.extend(["apt", "aptSigning"]),
        ("apt", Proxy) => out.push("apt"),
        ("maven2", Hosted | Proxy) => out.push("maven"),
        ("docker", _) => out.push("docker"),
        ("oci", _) => out.push("oci"),
        ("alpine", Proxy | Group) => out.push("alpineSigning"),
        ("nuget", Proxy) => out.push("nugetProxy"),
        ("terraform", Hosted) => out.push("terraformSigning"),
        ("yum", Hosted) => out.push("yum"),
        _ => {}
    }
    if format == "docker" && kind == Proxy {
        out.push("dockerProxy");
    }
    out
}

/// Stage 1: the first Jackson-level refusal.
fn jackson_stage(body: &Map<String, Value>, kind: NexusType) -> NexusResult<()> {
    if kind == NexusType::Hosted {
        if let Some(storage) = obj(body, "storage") {
            let problem = match present(storage, "writePolicy") {
                None => Some("writePolicy is required".to_string()),
                Some(v) => {
                    let s = v
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string());
                    (!WRITE_POLICIES.contains(&s.to_ascii_uppercase().as_str())).then(|| {
                        format!(
                            "Invalid writePolicy: '{s}'. Valid values: {}",
                            WRITE_POLICIES.join(", ")
                        )
                    })
                }
            };
            if let Some(p) = problem {
                return Err(NexusError::validation([(
                    "storage",
                    construct_error(HOSTED_STORAGE, &p),
                )]));
            }
        }
    }
    let enums: [(&str, &str, &str, &[&str]); 3] = [
        ("raw", "contentDisposition", DISPOSITION_CLASS, DISPOSITIONS),
        (
            "nugetProxy",
            "nugetVersion",
            NUGET_VERSION_CLASS,
            NUGET_VERSIONS,
        ),
        ("cosign", "enforcement", COSIGN_CLASS, COSIGN_ENFORCEMENTS),
    ];
    for (block, field, class, values) in enums {
        let Some(v) = obj(body, block)
            .and_then(|b| b.get(field))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if !values.contains(&v) {
            let msg = enum_error(class, values, v);
            return Err(NexusError::validation_entries(vec![
                ValidationEntry::new(block, msg.clone()),
                ValidationEntry::new(field, msg),
            ]));
        }
    }
    Ok(())
}

fn range(v: &mut Violations, field: &str, value: Option<&Value>, min: i64, max: i64) {
    let Some(n) = value.and_then(Value::as_i64) else {
        return;
    };
    if n < min {
        v.add(field, format!("must be greater than or equal to {min}"));
    } else if n > max {
        v.add(field, format!("must be less than or equal to {max}"));
    }
}

fn one_of(v: &mut Violations, field: &str, value: Option<&Value>, values: &[&str]) {
    if let Some(s) = value.and_then(Value::as_str) {
        if !values.contains(&s) {
            v.add(field, format!("must be one of {}", values.join(", ")));
        }
    }
}

/// The `proxy.remoteUrl` syntax rule: `Some((field, message))` when refused.
pub fn remote_url_error(url: &str) -> Option<(&'static str, &'static str)> {
    match reqwest::Url::parse(url) {
        Err(_) => Some(("proxy.remoteUrl", URI_MESSAGE)),
        Ok(u) if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() => {
            Some(("proxy.remoteUrl", URL_MESSAGE))
        }
        Ok(_) => None,
    }
}

/// Stage 2: bean validation, every violation together.
fn bean_stage(
    body: &Map<String, Value>,
    fmt: &NexusFormat,
    kind: NexusType,
    op: Op,
) -> NexusResult<()> {
    let mut v = Violations::new(op.arg());
    let mut req = Violations::new(op.request());
    match body.get("name").and_then(Value::as_str) {
        None | Some("") => {
            v.add("name", "must not be empty");
        }
        Some(n) if !valid_name(n) => {
            v.add("name", NAME_TEMPLATE);
        }
        Some(_) => {}
    }
    if present(body, "online").is_none() {
        v.add("online", "must not be null");
    }
    match obj(body, "storage") {
        None => {
            v.add("storage", "must not be null");
        }
        Some(storage) => {
            if present(storage, "strictContentTypeValidation").is_none() {
                v.add("storage.strictContentTypeValidation", "must not be null");
            }
        }
    }

    if kind == NexusType::Group {
        let empty = obj(body, "group")
            .and_then(|g| present(g, "memberNames"))
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty);
        if empty {
            v.add("group.memberNames", "must not be empty");
        }
    }

    for block in required_blocks(fmt.name, kind) {
        if present(body, block).is_none() {
            req.add(block, "must not be null");
        }
    }

    if kind == NexusType::Proxy {
        if let Some(url) = obj(body, "proxy").and_then(|p| p.get("remoteUrl")) {
            match url.as_str() {
                Some(u) => {
                    if let Some((field, msg)) = remote_url_error(u) {
                        v.add(field, msg);
                    }
                }
                None => {
                    v.add("proxy.remoteUrl", "must not be null");
                }
            }
        }
        if let Some(conn) = obj(body, "httpClient").and_then(|h| obj(h, "connection")) {
            range(
                &mut v,
                "httpClient.connection.retries",
                conn.get("retries"),
                0,
                10,
            );
            range(
                &mut v,
                "httpClient.connection.timeout",
                conn.get("timeout"),
                1,
                3600,
            );
        }
    }

    if let Some(block) = connector_block(fmt.name) {
        if let Some(c) = obj(body, block) {
            for f in ["v1Enabled", "forceBasicAuth"] {
                if present(c, f).is_none() {
                    req.add(&format!("{block}.{f}"), "must not be null");
                }
            }
            for f in ["httpPort", "httpsPort"] {
                if let Some(p) = present(c, f) {
                    if !p.as_i64().is_some_and(|n| (1..=65535).contains(&n)) {
                        req.add(&format!("{block}.{f}"), PORT_TEMPLATE);
                    }
                }
            }
        }
    }

    if fmt.name == "maven2" && kind != NexusType::Group {
        if let Some(m) = obj(body, "maven") {
            for (field, values) in [
                ("versionPolicy", &["RELEASE", "SNAPSHOT", "MIXED"][..]),
                ("layoutPolicy", &["STRICT", "PERMISSIVE"][..]),
            ] {
                let key = format!("maven.{field}");
                if m.get(field)
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    req.add(&key, "must not be empty");
                } else {
                    one_of(&mut req, &key, m.get(field), values);
                }
            }
            one_of(
                &mut req,
                "maven.contentDisposition",
                m.get("contentDisposition"),
                DISPOSITIONS,
            );
        }
    }
    if fmt.name == "apt" {
        if kind == NexusType::Hosted {
            if let Some(a) = obj(body, "apt") {
                if a.get("distribution")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    req.add("apt.distribution", "must not be empty");
                }
            }
            if let Some(s) = obj(body, "aptSigning") {
                if s.get("keypair")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    req.add("aptSigning.keypair", "must not be empty");
                }
            }
        }
        if kind == NexusType::Proxy {
            if let Some(a) = obj(body, "apt") {
                if present(a, "flat").is_none() {
                    req.add("apt.flat", "must not be null");
                }
            }
        }
    }
    if fmt.name == "terraform" && kind == NexusType::Hosted {
        if let Some(s) = obj(body, "terraformSigning") {
            if s.get("keypair")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                v.add("terraformSigning.keypair", "must not be empty");
            }
        }
    }
    if fmt.name == "docker" && kind == NexusType::Proxy {
        if let Some(d) = obj(body, "dockerProxy") {
            if d.get("indexType")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                req.add("dockerProxy.indexType", "must not be empty");
            }
            range(
                &mut req,
                "dockerProxy.layerDownloadTimeoutMinutes",
                d.get("layerDownloadTimeoutMinutes"),
                1,
                1440,
            );
        }
    }

    let mut entries = match v.finish() {
        Ok(()) => Vec::new(),
        Err(e) => e.into_entries(),
    };
    if let Err(e) = req.finish() {
        entries.extend(e.into_entries());
    }
    if entries.is_empty() {
        Ok(())
    } else {
        Err(NexusError::validation_entries(entries))
    }
}

fn facets(kind: &str, problem: String) -> NexusError {
    // Nexus wraps the facet text in quotes without escaping it: the inner
    // quotes and the newlines arrive as they are.
    NexusError::star_raw(
        StatusCode::BAD_REQUEST,
        format!("\"Failed to {kind} facets; 1 failure\n{problem}\""),
    )
}

/// A business-rule error `{"id":"*","message":"\"<text>\""}` whose text
/// may itself contain quotes (sent unescaped, as Nexus does).
fn quoted(text: &str) -> NexusError {
    NexusError::star_raw(StatusCode::BAD_REQUEST, format!("\"{text}\""))
}

/// A Jackson refusal of a nested value reported as a facet error: the
/// message of the deserializer (`Cannot deserialize value of type ...`).
fn nested_jackson(text: String) -> NexusError {
    quoted(&format!(
        "{text}\n at [Source: UNKNOWN; byte offset: #UNKNOWN]"
    ))
}

/// Whether `s` is a `java.net.URI` (relative references included): no
/// whitespace or characters the URI grammar never allows.
fn java_uri(s: &str) -> bool {
    !s.chars().any(|c| {
        c.is_whitespace()
            || c.is_control()
            || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`')
    }) && !s.starts_with(':')
}

/// An AWS access key id: 20 upper-case letters/digits with a key-type prefix.
fn aws_access_key_id(s: &str) -> bool {
    s.len() == 20
        && ["AKIA", "ASIA", "AIDA", "AROA", "ANPA", "AGPA"]
            .iter()
            .any(|p| s.starts_with(p))
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Why `url` is no usable huggingface Xet CAS URL (REQ-NEXUS-FMT-B-042):
/// it must be an absolute `https://` URI with a host.
pub fn xet_cas_url_error(url: &str) -> Option<String> {
    let no_host =
        || format!("xetCasUrl must be a valid absolute URI with a host (received: {url})");
    let Some((scheme, rest)) = url.split_once("://") else {
        return Some(no_host());
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Some(format!("xetCasUrl must use https:// (received: {url})"));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if host.starts_with('[') {
        host
    } else {
        host.split(':').next().unwrap_or_default()
    };
    if host.is_empty() || !java_uri(url) {
        return Some(no_host());
    }
    None
}

/// The `HelperBean` checks Nexus runs on the converted configuration: the
/// docker/oci connector rules (REQ-NEXUS-FMT-A-016), quarantine removal
/// without a firewall server (004) and the PRO-only group writable member
/// (006).
fn helper_stage(body: &Map<String, Value>, fmt: &NexusFormat, kind: NexusType) -> NexusResult<()> {
    if let Some(block) = connector_block(fmt.name) {
        if let Some(c) = obj(body, block) {
            let http = present(c, "httpPort").and_then(Value::as_i64);
            let https = present(c, "httpsPort").and_then(Value::as_i64);
            if http.is_some() && http == https {
                return Err(NexusError::validation([
                    (
                        format!("HelperBean.attributes.{block}.httpPort"),
                        PORTS_DIFFERENT,
                    ),
                    (
                        format!("HelperBean.attributes.{block}.httpsPort"),
                        PORTS_DIFFERENT,
                    ),
                ]));
            }
            let subdomain = present(c, "subdomain");
            if let Some(s) = subdomain {
                if !s.as_str().is_some_and(valid_subdomain) {
                    return Err(NexusError::validation([(
                        format!("HelperBean.attributes.{block}.subdomain"),
                        SUBDOMAIN_MESSAGE,
                    )]));
                }
            }
            let path_enabled = c.get("pathEnabled").and_then(Value::as_bool) == Some(true);
            if path_enabled && (subdomain.is_some() || http.is_some() || https.is_some()) {
                return Err(NexusError::validation([(
                    format!("HelperBean.attributes.{block}.pathEnabled"),
                    PATH_ENABLED_MESSAGE,
                )]));
            }
        }
    }
    if fmt.name == "huggingface" {
        if let Some(url) = obj(body, "xet")
            .and_then(|x| x.get("xetCasUrl"))
            .and_then(Value::as_str)
        {
            if let Some(msg) = xet_cas_url_error(url) {
                return Err(NexusError::validation_entries(vec![
                    ValidationEntry::new("xet", msg.clone()),
                    ValidationEntry::new("xetCasUrl", msg),
                ]));
            }
        }
    }
    if matches!(fmt.name, "npm" | "pypi") {
        if kind == NexusType::Proxy {
            let removal = obj(body, fmt.name).is_some_and(|b| {
                ["removeQuarantined", "removeQuarantinedVersions"]
                    .iter()
                    .any(|k| b.get(*k).and_then(Value::as_bool) == Some(true))
            });
            if removal {
                return Err(NexusError::validation([(
                    "HelperBean.firewall.mode",
                    FIREWALL_MESSAGE,
                )]));
            }
        }
        if kind == NexusType::Group
            && obj(body, "group").is_some_and(|g| present(g, "writableMember").is_some())
        {
            return Err(NexusError::validation([(
                "HelperBean.writableMember",
                WRITABLE_MEMBER_MESSAGE,
            )]));
        }
    }
    Ok(())
}

/// Stage 3: the facet configuration errors.
fn facet_stage(
    body: &Map<String, Value>,
    fmt: &NexusFormat,
    kind: NexusType,
    op: Op,
) -> NexusResult<()> {
    let facet_verb = match op {
        Op::Create => "initialize",
        Op::Update => "update",
    };
    if fmt.name == "nuget" && kind == NexusType::Proxy {
        let age = obj(body, "nugetProxy")
            .and_then(|n| n.get("queryCacheItemMaxAge"))
            .and_then(Value::as_i64);
        if age.is_some_and(|a| a < 0) {
            return Err(facets(
                facet_verb,
                "Cannot specify a negative durationAmount.".to_string(),
            ));
        }
    }
    if fmt.name == "yum" && kind == NexusType::Hosted {
        let policy = obj(body, "yum")
            .and_then(|y| y.get("deployPolicy"))
            .and_then(Value::as_str);
        if let Some(p) = policy.filter(|p| !DEPLOY_POLICIES.contains(p)) {
            return Err(nested_jackson(enum_error(
                DEPLOY_POLICY_CLASS,
                DEPLOY_POLICIES,
                p,
            )));
        }
    }
    if fmt.name == "docker" && kind == NexusType::Proxy {
        let d = obj(body, "dockerProxy");
        if let Some(url) = d.and_then(|d| d.get("indexUrl")).and_then(Value::as_str) {
            if !java_uri(url) {
                return Err(nested_jackson(format!(
                    "Cannot deserialize value of type `java.net.URI` from String {}: not a valid representation",
                    serde_json::to_string(url).unwrap_or_default()
                )));
            }
        }
        let key = d
            .and_then(|d| obj(d, "ecrAuth"))
            .and_then(|e| e.get("accessKeyId"))
            .and_then(Value::as_str);
        if key.is_some_and(|k| !aws_access_key_id(k)) {
            return Err(quoted(ECR_KEY_MESSAGE));
        }
    }
    if fmt.name == "oci" {
        let enforcement = obj(body, "cosign")
            .and_then(|c| c.get("enforcement"))
            .and_then(Value::as_str);
        if enforcement == Some("KEYLESS") {
            return Err(quoted(KEYLESS_MESSAGE));
        }
    }
    if kind == NexusType::Proxy {
        let t = obj(body, "httpClient")
            .and_then(|h| obj(h, "authentication"))
            .and_then(|a| a.get("type"))
            .and_then(Value::as_str);
        if let Some(t) = t.filter(|t| !AUTH_TYPES.contains(t)) {
            return Err(facets(
                "validate",
                format!(
                    "Unknown AuthenticationConfiguration type: {t} (through reference chain: org.sonatype.nexus.repository.httpclient.HttpClientConfig[\"authentication\"])"
                ),
            ));
        }
        if fmt.name == "docker" {
            let it = obj(body, "dockerProxy")
                .and_then(|d| d.get("indexType"))
                .and_then(Value::as_str);
            if let Some(it) = it.filter(|it| !INDEX_TYPES.contains(it)) {
                let class = INDEX_TYPE_CLASS.trim_end_matches("$IndexType");
                return Err(facets(
                    "validate",
                    format!(
                        "{}\n at [Source: UNKNOWN; byte offset: #UNKNOWN] (through reference chain: {class}[\"indexType\"])",
                        enum_error(INDEX_TYPE_CLASS, INDEX_TYPES, it)
                    ),
                ));
            }
        }
    }
    if fmt.name == "terraform" && kind == NexusType::Hosted {
        let key = obj(body, "terraformSigning")
            .and_then(|s| s.get("keypair"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !key.contains(PGP_HEADER) {
            return Err(facets(
                "initialize",
                format!(
                    "Invalid GPG key format: missing PGP private key block header. Expected '{PGP_HEADER}'"
                ),
            ));
        }
    }
    Ok(())
}

/// Every rule of the create/update model that needs no database.
pub fn validate(
    body: &Map<String, Value>,
    fmt: &NexusFormat,
    kind: NexusType,
    op: Op,
) -> NexusResult<()> {
    jackson_stage(body, kind)?;
    bean_stage(body, fmt, kind, op)?;
    helper_stage(body, fmt, kind)?;
    facet_stage(body, fmt, kind, op)
}

/// The connector ports a body asks for: `(field, port)`.
pub fn requested_ports(body: &Map<String, Value>, format: &str) -> Vec<(&'static str, i64)> {
    let Some(block) = connector_block(format) else {
        return Vec::new();
    };
    let Some(c) = obj(body, block) else {
        return Vec::new();
    };
    ["httpPort", "httpsPort"]
        .into_iter()
        .filter_map(|f| c.get(f).and_then(Value::as_i64).map(|p| (f, p)))
        .collect()
}

/// The port clash error (REQ-NEXUS-REPOS-037).
pub fn port_clash(field: &str, other: &str) -> NexusError {
    NexusError::validation([(
        format!("HelperBean.attributes.docker.{field}"),
        format!("Port must be unique (conflicts with repository '{other}')"),
    )])
}

#[cfg(test)]
mod tests {
    use super::super::formats::by_path;
    use super::*;
    use serde_json::json;

    fn o(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn hosted(extra: Value) -> Map<String, Value> {
        let mut b = o(json!({"name": "r", "online": true,
            "storage": {"blobStoreName": "default", "strictContentTypeValidation": true,
                        "writePolicy": "allow"}}));
        for (k, v) in o(extra) {
            b.insert(k, v);
        }
        b
    }

    fn proxy(extra: Value) -> Map<String, Value> {
        let mut b = o(json!({"name": "p", "online": true,
            "storage": {"blobStoreName": "default", "strictContentTypeValidation": true},
            "proxy": {"remoteUrl": "https://example.com/", "contentMaxAge": 1440, "metadataMaxAge": 1440},
            "negativeCache": {"enabled": true, "timeToLive": 1440},
            "httpClient": {"blocked": false, "autoBlock": true}}));
        for (k, v) in o(extra) {
            b.insert(k, v);
        }
        b
    }

    #[test]
    fn xet_cas_url_must_be_https_with_a_host() {
        assert_eq!(
            xet_cas_url_error("http://cas.example.invalid").as_deref(),
            Some("xetCasUrl must use https:// (received: http://cas.example.invalid)")
        );
        assert_eq!(
            xet_cas_url_error("https:///nohost").as_deref(),
            Some("xetCasUrl must be a valid absolute URI with a host (received: https:///nohost)")
        );
        assert!(xet_cas_url_error("nohost").is_some());
        assert!(xet_cas_url_error("https://u@:443/x").is_some());
        assert_eq!(xet_cas_url_error("https://cas.example.invalid"), None);
        assert_eq!(
            xet_cas_url_error("https://cas.example.invalid:8443/p"),
            None
        );
        let body = proxy(json!({"xet": {"enabled": true, "xetCasUrl": "http://x"}}));
        let e = entries(check("huggingface", NexusType::Proxy, &body));
        let msg = "xetCasUrl must use https:// (received: http://x)".to_string();
        assert_eq!(
            e,
            vec![("xet".into(), msg.clone()), ("xetCasUrl".into(), msg)]
        );
        let ok = proxy(json!({"xet": {"enabled": true, "xetCasUrl": "https://x"}}));
        assert!(check("huggingface", NexusType::Proxy, &ok).is_ok());
    }

    fn check(fmt: &str, kind: NexusType, body: &Map<String, Value>) -> NexusResult<()> {
        validate(body, by_path(fmt).unwrap(), kind, Op::Create)
    }

    fn entries(r: NexusResult<()>) -> Vec<(String, String)> {
        r.unwrap_err()
            .into_entries()
            .into_iter()
            .map(|e| (e.id, e.message))
            .collect()
    }

    fn has(r: NexusResult<()>, suffix: &str, msg: &str) {
        let e = entries(r);
        assert!(
            e.iter().any(|(id, m)| id.ends_with(suffix) && m == msg),
            "{suffix}={msg} not in {e:?}"
        );
    }

    fn star_message(r: NexusResult<()>) -> String {
        let resp = axum::response::IntoResponse::into_response(r.unwrap_err());
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // Test-only: a small, fully buffered error body.
        #[allow(clippy::disallowed_methods)]
        let body =
            futures::executor::block_on(axum::body::to_bytes(resp.into_body(), 64 * 1024)).unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["id"], "*");
        v["message"].as_str().unwrap().to_string()
    }

    fn group(fmt_extra: Value) -> Map<String, Value> {
        let mut b = hosted(json!({"group": {"memberNames": ["m"]}}));
        for (k, v) in o(fmt_extra) {
            b.insert(k, v);
        }
        b
    }

    #[test]
    fn maven_policies_are_required_and_enumerated() {
        let e = entries(check(
            "maven",
            NexusType::Hosted,
            &hosted(json!({"maven": {}})),
        ));
        assert_eq!(e.len(), 2, "{e:?}");
        assert!(e
            .iter()
            .all(|(id, m)| id.starts_with("createRepository.request.maven.")
                && m == "must not be empty"));
        let r = check(
            "maven",
            NexusType::Proxy,
            &proxy(
                json!({"maven": {"versionPolicy": "RELEASE", "layoutPolicy": "LOOSE",
                "contentDisposition": "EMBED"}}),
            ),
        );
        let e = entries(r);
        assert!(e.contains(&(
            "createRepository.request.maven.layoutPolicy".into(),
            "must be one of STRICT, PERMISSIVE".into()
        )));
        assert!(e.contains(&(
            "createRepository.request.maven.contentDisposition".into(),
            "must be one of INLINE, ATTACHMENT".into()
        )));
        // A maven group has no maven block rules.
        assert!(check("maven", NexusType::Group, &group(json!({}))).is_ok());
    }

    #[test]
    fn quarantine_removal_and_writable_member_need_licences() {
        for (fmt, key) in [
            ("npm", "removeQuarantined"),
            ("npm", "removeQuarantinedVersions"),
            ("pypi", "removeQuarantined"),
            ("pypi", "removeQuarantinedVersions"),
        ] {
            let e = entries(check(
                fmt,
                NexusType::Proxy,
                &proxy(json!({ fmt: { key: true } })),
            ));
            assert_eq!(
                e,
                vec![("HelperBean.firewall.mode".into(), FIREWALL_MESSAGE.into())]
            );
            assert!(check(
                fmt,
                NexusType::Proxy,
                &proxy(json!({ fmt: { key: false } }))
            )
            .is_ok());
        }
        for fmt in ["npm", "pypi"] {
            let e = entries(check(
                fmt,
                NexusType::Group,
                &group(json!({"group": {"memberNames": ["m"], "writableMember": "m"}})),
            ));
            assert_eq!(
                e,
                vec![(
                    "HelperBean.writableMember".into(),
                    WRITABLE_MEMBER_MESSAGE.into()
                )]
            );
        }
        let maven = group(json!({"group": {"memberNames": ["m"], "writableMember": "m"}}));
        assert!(check("maven", NexusType::Group, &maven).is_ok());
    }

    #[test]
    fn connector_helper_rules() {
        for blk in ["docker", "oci"] {
            let c = |extra: Value| {
                let mut c = o(json!({"v1Enabled": false, "forceBasicAuth": false}));
                for (k, v) in o(extra) {
                    c.insert(k, v);
                }
                hosted(json!({ blk: c }))
            };
            let e = entries(check(
                blk,
                NexusType::Hosted,
                &c(json!({"httpPort": 28090, "httpsPort": 28090})),
            ));
            assert_eq!(e.len(), 2);
            assert!(e.iter().all(|(_, m)| m == PORTS_DIFFERENT));
            has(
                check(blk, NexusType::Hosted, &c(json!({"httpPort": 0}))),
                &format!("request.{blk}.httpPort"),
                PORT_TEMPLATE,
            );
            has(
                check(blk, NexusType::Hosted, &c(json!({"subdomain": "9bad"}))),
                &format!("HelperBean.attributes.{blk}.subdomain"),
                SUBDOMAIN_MESSAGE,
            );
            for extra in [
                json!({"pathEnabled": true, "subdomain": "sub"}),
                json!({"pathEnabled": true, "httpPort": 28092}),
                json!({"pathEnabled": true, "httpsPort": 28093}),
            ] {
                let e = entries(check(blk, NexusType::Hosted, &c(extra)));
                assert_eq!(
                    e,
                    vec![(
                        format!("HelperBean.attributes.{blk}.pathEnabled"),
                        PATH_ENABLED_MESSAGE.into()
                    )]
                );
            }
            assert!(check(blk, NexusType::Hosted, &c(json!({"pathEnabled": true}))).is_ok());
            has(
                check(blk, NexusType::Hosted, &hosted(json!({ blk: {} }))),
                &format!("request.{blk}.v1Enabled"),
                "must not be null",
            );
        }
    }

    #[test]
    fn docker_proxy_rules() {
        let d = json!({"v1Enabled": false, "forceBasicAuth": false});
        let p = |dp: Value| proxy(json!({"docker": d.clone(), "dockerProxy": dp}));
        for (n, msg) in [
            (0, "must be greater than or equal to 1"),
            (1441, "must be less than or equal to 1440"),
        ] {
            has(
                check(
                    "docker",
                    NexusType::Proxy,
                    &p(json!({"indexType": "REGISTRY", "layerDownloadTimeoutMinutes": n})),
                ),
                "request.dockerProxy.layerDownloadTimeoutMinutes",
                msg,
            );
        }
        let m = star_message(check(
            "docker",
            NexusType::Proxy,
            &p(json!({"indexType": "CUSTOM", "indexUrl": "not a url"})),
        ));
        assert!(
            m.contains("Cannot deserialize value of type `java.net.URI` from String \"not a url\""),
            "{m}"
        );
        assert!(check(
            "docker",
            NexusType::Proxy,
            &p(json!({"indexType": "CUSTOM", "indexUrl": "https://index.example.org/"}))
        )
        .is_ok());
        let m = star_message(check(
            "docker",
            NexusType::Proxy,
            &p(json!({"indexType": "REGISTRY", "ecrAuth": {"accessKeyId": "AKIAEXAMPLE"}})),
        ));
        assert_eq!(m, format!("\"{ECR_KEY_MESSAGE}\""));
        assert!(check(
            "docker",
            NexusType::Proxy,
            &p(json!({"indexType": "REGISTRY",
                "ecrAuth": {"accessKeyId": "AKIAIOSFODNN7EXAMPLE"}}))
        )
        .is_ok());
    }

    #[test]
    fn nuget_yum_and_cosign_business_rules() {
        let n = proxy(json!({"nugetProxy": {"nugetVersion": "V3", "queryCacheItemMaxAge": -5}}));
        assert_eq!(
            star_message(check("nuget", NexusType::Proxy, &n)),
            "\"Failed to initialize facets; 1 failure\nCannot specify a negative durationAmount.\""
        );
        let m = star_message(validate(
            &n,
            by_path("nuget").unwrap(),
            NexusType::Proxy,
            Op::Update,
        ));
        assert!(m.starts_with("\"Failed to update facets"), "{m}");
        let m = star_message(check(
            "yum",
            NexusType::Hosted,
            &hosted(json!({"yum": {"deployPolicy": "LAX"}})),
        ));
        assert!(m.contains("from String \"LAX\": not one of the values accepted for Enum class: [STRICT, PERMISSIVE]"), "{m}");
        assert!(check("yum", NexusType::Hosted, &hosted(json!({"yum": {}}))).is_ok());
        let oci = |e: &str| {
            hosted(json!({"oci": {"v1Enabled": false, "forceBasicAuth": false},
                "cosign": {"enforcement": e}}))
        };
        let e = entries(check("oci", NexusType::Hosted, &oci("ENFORCE")));
        assert_eq!(e.len(), 2);
        assert!(e[0].1.contains("[KEYLESS, NONE]"));
        assert_eq!(
            star_message(check("oci", NexusType::Hosted, &oci("KEYLESS"))),
            format!("\"{KEYLESS_MESSAGE}\"")
        );
        assert!(check("oci", NexusType::Hosted, &oci("NONE")).is_ok());
    }

    #[test]
    fn apt_hosted_needs_a_distribution() {
        has(
            check(
                "apt",
                NexusType::Hosted,
                &hosted(json!({"apt": {}, "aptSigning": {"keypair": "k"}})),
            ),
            "request.apt.distribution",
            "must not be empty",
        );
    }

    #[test]
    fn java_uris_and_aws_key_ids() {
        assert!(java_uri("https://x/") && java_uri("relative/path"));
        assert!(!java_uri("not a url") && !java_uri("a{b}"));
        assert!(aws_access_key_id("AKIAIOSFODNN7EXAMPLE"));
        assert!(!aws_access_key_id("AKIAEXAMPLE"));
        assert!(!aws_access_key_id("akiaiosfodnn7example"));
        assert!(!aws_access_key_id("XKIAIOSFODNN7EXAMPLE"));
    }

    #[test]
    fn names() {
        for ok in ["a", "nr-Name.ok_1", "-x", "1.2"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", ".a", "_a", "a b", "a!b", "a/b"] {
            assert!(!valid_name(bad), "{bad}");
        }
        has(
            check("raw", NexusType::Hosted, &hosted(json!({"name": "_x"}))),
            ".name",
            NAME_TEMPLATE,
        );
    }

    #[test]
    fn common_fields() {
        assert!(check("raw", NexusType::Hosted, &hosted(json!({}))).is_ok());
        let r = check(
            "raw",
            NexusType::Hosted,
            &o(json!({"online": true,
            "storage": {"strictContentTypeValidation": true, "writePolicy": "allow"}})),
        );
        has(r, "arg0.name", "must not be empty");
        let r = check("raw", NexusType::Hosted, &o(json!({"name": "x"})));
        let e = entries(r);
        assert_eq!(e.len(), 2);
    }

    #[test]
    fn group_members_are_required() {
        let base = hosted(json!({"storage": {"strictContentTypeValidation": true}}));
        let e = entries(check("raw", NexusType::Group, &base));
        assert!(e
            .iter()
            .any(|(id, m)| id.ends_with(".request.group") && m == "must not be null"));
        assert!(e
            .iter()
            .any(|(id, m)| id.ends_with(".group.memberNames") && m == "must not be empty"));
        for members in [
            json!({}),
            json!({"memberNames": []}),
            json!({"memberNames": null}),
        ] {
            let mut g = base.clone();
            g.insert("group".into(), members);
            let e = entries(check("raw", NexusType::Group, &g));
            assert!(e
                .iter()
                .any(|(id, m)| id.ends_with(".group.memberNames") && m == "must not be empty"));
            assert!(!e.iter().any(|(id, _)| id.ends_with(".request.group")));
        }
    }

    #[test]
    fn write_policy() {
        let b = hosted(
            json!({"storage": {"strictContentTypeValidation": true, "writePolicy": "Allow_Once"}}),
        );
        assert!(check("raw", NexusType::Hosted, &b).is_ok());
        let b = hosted(json!({"storage": {"strictContentTypeValidation": true}}));
        let e = entries(check("raw", NexusType::Hosted, &b));
        assert_eq!(e[0].0, "storage");
        assert!(e[0].1.ends_with("problem: writePolicy is required"));
        let mut g = b.clone();
        g.insert("group".into(), json!({"memberNames": ["m"]}));
        assert!(check("raw", NexusType::Group, &g).is_ok());
        let b = hosted(
            json!({"storage": {"strictContentTypeValidation": true, "writePolicy": "sometimes"}}),
        );
        let e = entries(check("raw", NexusType::Hosted, &b));
        assert!(e[0]
            .1
            .ends_with("Invalid writePolicy: 'sometimes'. Valid values: ALLOW, ALLOW_ONCE, DENY"));
    }

    #[test]
    fn format_blocks() {
        has(
            check("maven", NexusType::Hosted, &hosted(json!({}))),
            ".request.maven",
            "must not be null",
        );
        has(
            check(
                "maven",
                NexusType::Hosted,
                &hosted(json!({"maven": {"versionPolicy": "X", "layoutPolicy": "LOOSE"}})),
            ),
            ".maven.layoutPolicy",
            "must be one of STRICT, PERMISSIVE",
        );
        has(
            check("oci", NexusType::Hosted, &hosted(json!({}))),
            ".request.oci",
            "must not be null",
        );
        has(
            check("alpine", NexusType::Proxy, &proxy(json!({}))),
            ".request.alpineSigning",
            "must not be null",
        );
        assert!(check("alpine", NexusType::Hosted, &hosted(json!({}))).is_ok());
        has(
            check("yum", NexusType::Hosted, &hosted(json!({}))),
            ".request.yum",
            "must not be null",
        );
        has(
            check("nuget", NexusType::Proxy, &proxy(json!({}))),
            ".request.nugetProxy",
            "must not be null",
        );
        has(
            check(
                "apt",
                NexusType::Hosted,
                &hosted(json!({"apt": {"distribution": "j"}, "aptSigning": {"keypair": ""}})),
            ),
            ".aptSigning.keypair",
            "must not be empty",
        );
        has(
            check(
                "apt",
                NexusType::Proxy,
                &proxy(json!({"apt": {"distribution": "j"}})),
            ),
            ".apt.flat",
            "must not be null",
        );
        let raw = entries(check(
            "raw",
            NexusType::Hosted,
            &hosted(json!({"raw": {"contentDisposition": "SIDEWAYS"}})),
        ));
        assert_eq!(raw.len(), 2);
        assert_eq!(raw[1].0, "contentDisposition");
        let nu = entries(check(
            "nuget",
            NexusType::Proxy,
            &proxy(json!({"nugetProxy": {"nugetVersion": "V9"}})),
        ));
        assert!(nu[1].1.contains("[V2, V3]"));
    }

    #[test]
    fn proxy_rules() {
        assert!(check("raw", NexusType::Proxy, &proxy(json!({}))).is_ok());
        for blk in ["proxy", "negativeCache", "httpClient"] {
            let mut b = proxy(json!({}));
            b.remove(blk);
            has(
                check("pypi", NexusType::Proxy, &b),
                &format!(".request.{blk}"),
                "must not be null",
            );
        }
        let b = proxy(json!({"proxy": {"remoteUrl": "not a url"}}));
        has(
            check("raw", NexusType::Proxy, &b),
            ".proxy.remoteUrl",
            URI_MESSAGE,
        );
        let b = proxy(json!({"proxy": {"remoteUrl": "ftp://example.com/"}}));
        has(
            check("raw", NexusType::Proxy, &b),
            ".remoteUrl",
            URL_MESSAGE,
        );
        for (c, suffix, msg) in [
            (
                json!({"retries": 11}),
                ".connection.retries",
                "must be less than or equal to 10",
            ),
            (
                json!({"retries": -1}),
                ".connection.retries",
                "must be greater than or equal to 0",
            ),
            (
                json!({"timeout": 0}),
                ".connection.timeout",
                "must be greater than or equal to 1",
            ),
            (
                json!({"timeout": 3601}),
                ".connection.timeout",
                "must be less than or equal to 3600",
            ),
        ] {
            let b = proxy(
                json!({"httpClient": {"blocked": false, "autoBlock": true, "connection": c}}),
            );
            has(check("raw", NexusType::Proxy, &b), suffix, msg);
        }
        let b = proxy(json!({"httpClient": {"connection": {"retries": 10, "timeout": 3600}}}));
        assert!(check("raw", NexusType::Proxy, &b).is_ok());
        let b = proxy(json!({"httpClient": {"authentication": {"type": "bogus"}}}));
        let e = entries(check("raw", NexusType::Proxy, &b));
        assert_eq!(e[0].0, "*");
        assert_eq!(
            e[0].1,
            "\"Failed to validate facets; 1 failure\nUnknown AuthenticationConfiguration type: bogus (through reference chain: org.sonatype.nexus.repository.httpclient.HttpClientConfig[\"authentication\"])\""
        );
        let b = proxy(
            json!({"httpClient": {"authentication": {"type": "bearerToken", "bearerToken": "t"}}}),
        );
        assert!(check("raw", NexusType::Proxy, &b).is_ok());
    }

    #[test]
    fn docker_rules() {
        let d = json!({"v1Enabled": false, "forceBasicAuth": true});
        assert!(check("docker", NexusType::Hosted, &hosted(json!({"docker": d}))).is_ok());
        has(
            check("docker", NexusType::Hosted, &hosted(json!({}))),
            ".request.docker",
            "must not be null",
        );
        for p in [0, 70000] {
            let b = hosted(
                json!({"docker": {"v1Enabled": false, "forceBasicAuth": true, "httpsPort": p}}),
            );
            has(
                check("docker", NexusType::Hosted, &b),
                ".docker.httpsPort",
                PORT_TEMPLATE,
            );
        }
        for s in ["Bad_Sub", "1abc", "abc-", &format!("a{}", "b".repeat(63))] {
            let b = hosted(
                json!({"docker": {"v1Enabled": false, "forceBasicAuth": true, "subdomain": s}}),
            );
            has(
                check("docker", NexusType::Hosted, &b),
                ".docker.subdomain",
                SUBDOMAIN_MESSAGE,
            );
        }
        assert!(valid_subdomain("nr-sub1"));
        has(
            check(
                "docker",
                NexusType::Hosted,
                &hosted(json!({"docker": {"v1Enabled": false}})),
            ),
            ".docker.forceBasicAuth",
            "must not be null",
        );
        let p = proxy(json!({"docker": d}));
        has(
            check("docker", NexusType::Proxy, &p),
            ".request.dockerProxy",
            "must not be null",
        );
        let p = proxy(json!({"docker": d, "dockerProxy": {}}));
        has(
            check("docker", NexusType::Proxy, &p),
            ".dockerProxy.indexType",
            "must not be empty",
        );
        let p = proxy(json!({"docker": d, "dockerProxy": {"indexType": "NOPE"}}));
        assert!(check("docker", NexusType::Proxy, &p).is_err());
        let p = proxy(json!({"docker": d, "dockerProxy": {"indexType": "HUB"}}));
        assert!(check("docker", NexusType::Proxy, &p).is_ok());
        let b = hosted(json!({"docker": {"httpPort": 5000, "httpsPort": 5001}}));
        assert_eq!(
            requested_ports(&b, "docker"),
            vec![("httpPort", 5000), ("httpsPort", 5001)]
        );
        assert!(requested_ports(&b, "raw").is_empty());
        assert_eq!(
            port_clash("httpPort", "a").into_entries()[0].id,
            "HelperBean.attributes.docker.httpPort"
        );
    }

    #[test]
    fn terraform_key() {
        has(
            check("terraform", NexusType::Hosted, &hosted(json!({}))),
            ".request.terraformSigning",
            "must not be null",
        );
        let b = hosted(json!({"terraformSigning": {"keypair": "not a key"}}));
        assert!(check("terraform", NexusType::Hosted, &b).is_err());
        let b = hosted(json!({"terraformSigning": {"keypair": format!("{PGP_HEADER}\nx")}}));
        assert!(check("terraform", NexusType::Hosted, &b).is_ok());
        assert!(check("terraform", NexusType::Proxy, &proxy(json!({}))).is_ok());
    }
}
