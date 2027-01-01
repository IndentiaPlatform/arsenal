//! Nexus repository documents: what a create/update body keeps in the side
//! row, and the document `GET /v1/repositories/{format}/{type}/{name}`
//! renders from the native repository plus that row (N2.1).
//!
//! The renderer is a fixed model per format/type built from shared blocks
//! (`storage`, `proxy`, `negativeCache`, `httpClient`, `group`, `cleanup`,
//! `component`, format blocks): it emits the compatibility key set
//! (REQ-NEXUS-REPOS-101..126 "Common to all formats"), fills every default
//! the oracle reports for a field that was never sent, and never echoes a
//! key the model does not know. Native fields are authoritative (`name`,
//! `url`, `format`, `type`, the proxy's remote URL); a repository created
//! through the native or Artifactory API has no side document and renders
//! from defaults alone.

use serde_json::{json, Map, Value};

use super::formats::NexusType;

/// Keys a document never stores: they are derived from the native row.
const DERIVED: &[&str] = &["name", "url", "format", "type"];

/// The blob store of a repository without one.
pub const DEFAULT_BLOB_STORE: &str = "default";

/// The side document of a create/update body: every key except the
/// derived ones, with `storage.writePolicy` upper-cased (Nexus accepts it
/// in any case and renders it upper-case).
pub fn side_document(body: &Map<String, Value>) -> Map<String, Value> {
    let mut doc: Map<String, Value> = body
        .iter()
        .filter(|(k, _)| !DERIVED.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let Some(Value::Object(storage)) = doc.get_mut("storage") {
        if let Some(Value::String(p)) = storage.get_mut("writePolicy") {
            *p = p.to_ascii_uppercase();
        }
    }
    doc
}

/// The format rules a stored document follows (REQ-NEXUS-FMT-A-002, 003,
/// 006, 012, 013, 017): request aliases folded into the key the read
/// shows, values Nexus drops removed.
pub fn normalize_format(doc: &mut Map<String, Value>, format: &str, t: NexusType) {
    fn block_mut<'a>(
        doc: &'a mut Map<String, Value>,
        key: &str,
    ) -> Option<&'a mut Map<String, Value>> {
        doc.get_mut(key).and_then(Value::as_object_mut)
    }
    if matches!(format, "npm" | "pypi") {
        if let Some(b) = block_mut(doc, format) {
            if let Some(v) = b.remove("removeQuarantined") {
                b.entry("removeQuarantinedVersions").or_insert(v);
            }
            if format == "pypi" {
                if let Some(v) = b.remove("indexPath") {
                    b.insert("suffix".into(), v);
                }
            }
        }
    }
    if t == NexusType::Group {
        if let Some(g) = block_mut(doc, "group") {
            g.remove("writableMember");
        }
    }
    if format == "nuget" {
        if let Some(Value::String(u)) =
            block_mut(doc, "nugetProxy").and_then(|n| n.get_mut("symbolServerUrl"))
        {
            while u.ends_with('/') {
                u.pop();
            }
        }
    }
    if format == "yum" && t == NexusType::Hosted {
        doc.remove("yumSigning");
    }
    if format == "oci" {
        if let Some(c) = block_mut(doc, "cosign") {
            let none = c
                .get("enforcement")
                .and_then(Value::as_str)
                .is_none_or(|e| e == "NONE");
            if none {
                c.remove("identityRegex");
                c.remove("issuerRegex");
            }
        }
    }
    if format == "docker" && t == NexusType::Proxy && has_ecr_secret(doc) {
        seal_ecr_secret(doc, &crate::services::auth_config_service::encryption_key());
    }
}

fn ecr_block(doc: &mut Map<String, Value>) -> Option<&mut Map<String, Value>> {
    doc.get_mut("dockerProxy")
        .and_then(Value::as_object_mut)
        .and_then(|d| d.get_mut("ecrAuth"))
        .and_then(Value::as_object_mut)
}

fn has_ecr_secret(doc: &mut Map<String, Value>) -> bool {
    ecr_block(doc)
        .is_some_and(|e| e.contains_key("secretAccessKey") || e.contains_key("sessionToken"))
}

/// Keep a docker proxy's ECR secret and session token only encrypted
/// (`secretEnc`, the upstream credential cipher), never in clear.
fn seal_ecr_secret(doc: &mut Map<String, Value>, key: &str) {
    let Some(e) = ecr_block(doc) else {
        return;
    };
    let secret = e.remove("secretAccessKey");
    let token = e.remove("sessionToken");
    if secret.is_some() || token.is_some() {
        let plain = json!({"secretAccessKey": secret, "sessionToken": token}).to_string();
        let sealed = crate::services::upstream_auth::encrypt_credentials_hex(&plain, key);
        e.insert("secretEnc".into(), json!(sealed));
    }
}

/// The blob store a body names (`storage.blobStoreName`).
pub fn blob_store_of(body: &Map<String, Value>) -> String {
    body.get("storage")
        .and_then(|s| s.get("blobStoreName"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BLOB_STORE)
        .to_string()
}

/// Everything [`render`] needs about one repository.
pub struct Source<'a> {
    pub name: &'a str,
    pub url: String,
    pub format: &'a str,
    pub kind: NexusType,
    pub online: bool,
    pub blob_store: &'a str,
    /// The native upstream URL of a proxy (authoritative over the side
    /// document's `proxy.remoteUrl`).
    pub remote_url: Option<&'a str>,
    /// The side document (empty when the repository has no side row).
    pub document: &'a Map<String, Value>,
}

// ------------------------------------------------------------ blocks ----

/// A stored value, `None` when absent or JSON null.
fn stored<'a>(doc: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    doc.get(key).filter(|v| !v.is_null())
}

/// The stored sub-object `key` of `doc` (empty when absent or not an
/// object).
fn sub<'a>(doc: &'a Map<String, Value>, key: &str) -> &'a Map<String, Value> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    doc.get(key)
        .and_then(Value::as_object)
        .unwrap_or_else(|| EMPTY.get_or_init(Map::new))
}

/// An object with exactly `fields`, each the stored value of `from` or the
/// default when absent/null.
fn block(from: &Map<String, Value>, fields: &[(&str, Value)]) -> Value {
    let out: Map<String, Value> = fields
        .iter()
        .map(|(k, d)| {
            (
                (*k).to_string(),
                stored(from, k).cloned().unwrap_or_else(|| d.clone()),
            )
        })
        .collect();
    Value::Object(out)
}

/// The stored block `key` as sent (secrets already stripped), else null.
fn as_stored(doc: &Map<String, Value>, key: &str) -> Value {
    stored(doc, key).cloned().unwrap_or(Value::Null)
}

/// Formats whose proxies report `storage.writePolicy` (the oracle and the
/// production export show it for these and omit it for apt/cargo/helm).
const PROXY_WRITE_POLICY: &[&str] = &["docker", "maven2", "npm", "nuget", "oci", "pypi", "raw"];

/// Formats whose hosted storage reports `latestPolicy` (always false: CE
/// ignores `true`).
const LATEST_POLICY: &[&str] = &["docker", "oci"];

fn storage(src: &Source<'_>) -> Value {
    let doc = sub(src.document, "storage");
    let mut out = Map::new();
    out.insert("blobStoreName".into(), json!(src.blob_store));
    out.insert(
        "strictContentTypeValidation".into(),
        stored(doc, "strictContentTypeValidation")
            .cloned()
            .unwrap_or(json!(true)),
    );
    let write_policy = match src.kind {
        NexusType::Hosted => Some("ALLOW_ONCE"),
        NexusType::Proxy if PROXY_WRITE_POLICY.contains(&src.format) => Some("ALLOW"),
        // The raw group reports the write policy of its (absent) storage.
        NexusType::Group if src.format == "raw" => Some("ALLOW"),
        _ => None,
    };
    if let Some(default) = write_policy {
        let wp = stored(doc, "writePolicy")
            .and_then(Value::as_str)
            .map(str::to_ascii_uppercase)
            .unwrap_or_else(|| default.to_string());
        out.insert("writePolicy".into(), json!(wp));
    }
    if src.kind == NexusType::Hosted && LATEST_POLICY.contains(&src.format) {
        out.insert("latestPolicy".into(), json!(false));
    }
    Value::Object(out)
}

fn proxy_block(src: &Source<'_>) -> Value {
    let doc = sub(src.document, "proxy");
    let mut out = block(
        doc,
        &[
            ("remoteUrl", Value::Null),
            ("contentMaxAge", json!(1440)),
            ("metadataMaxAge", json!(1440)),
            ("preserveEncodedCharacters", json!(false)),
        ],
    );
    if let Some(url) = src.remote_url {
        out["remoteUrl"] = json!(url);
    }
    out
}

fn negative_cache(doc: &Map<String, Value>) -> Value {
    block(
        sub(doc, "negativeCache"),
        &[("enabled", json!(true)), ("timeToLive", json!(1440))],
    )
}

fn http_client(doc: &Map<String, Value>) -> Value {
    let client = sub(doc, "httpClient");
    let connection = block(
        sub(client, "connection"),
        &[
            ("retries", Value::Null),
            ("userAgentSuffix", Value::Null),
            ("timeout", Value::Null),
            ("enableCircularRedirects", json!(false)),
            ("enableCookies", json!(false)),
            ("useTrustStore", json!(false)),
        ],
    );
    let mut out = block(
        client,
        &[("blocked", json!(false)), ("autoBlock", json!(true))],
    );
    out["connection"] = connection;
    out["authentication"] = as_stored(client, "authentication");
    out
}

/// `docker`/`oci` connector block.
fn connector(doc: &Map<String, Value>, key: &str) -> Value {
    block(
        sub(doc, key),
        &[
            ("v1Enabled", json!(false)),
            ("forceBasicAuth", json!(true)),
            ("httpPort", Value::Null),
            ("httpsPort", Value::Null),
            ("subdomain", Value::Null),
            ("pathEnabled", Value::Null),
        ],
    )
}

fn docker_proxy(doc: &Map<String, Value>) -> Value {
    let mut out = block(
        sub(doc, "dockerProxy"),
        &[
            ("indexType", json!("REGISTRY")),
            ("indexUrl", Value::Null),
            ("cacheForeignLayers", Value::Null),
            ("foreignLayerUrlWhitelist", json!([])),
            ("ecrAuth", Value::Null),
            ("layerDownloadTimeoutMinutes", Value::Null),
        ],
    );
    out["ecrAuth"] = ecr_auth(sub(sub(doc, "dockerProxy"), "ecrAuth"));
    out
}

/// The read of a docker proxy's `ecrAuth`: the access key id masked as 16
/// `*` plus its last 4 characters, never the secret or the session token
/// (REQ-NEXUS-FMT-A-015).
fn ecr_auth(e: &Map<String, Value>) -> Value {
    if e.is_empty() {
        return Value::Null;
    }
    let key = e
        .get("accessKeyId")
        .and_then(Value::as_str)
        .map(|k| {
            let tail: String = k
                .chars()
                .rev()
                .take(4)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            json!(format!("{}{tail}", "*".repeat(16)))
        })
        .unwrap_or(Value::Null);
    json!({
        "enabled": as_stored(e, "enabled"),
        "awsRegion": as_stored(e, "awsRegion"),
        "registryId": as_stored(e, "registryId"),
        "accessKeyId": key,
    })
}

/// The oci proxy index block (REQ-NEXUS-FMT-A-017): like `dockerProxy`
/// without ECR and timeout, and a null whitelist by default.
fn oci_proxy(doc: &Map<String, Value>) -> Value {
    block(
        sub(doc, "ociProxy"),
        &[
            ("indexType", json!("REGISTRY")),
            ("indexUrl", Value::Null),
            ("cacheForeignLayers", Value::Null),
            ("foreignLayerUrlWhitelist", Value::Null),
        ],
    )
}

/// A signing block read: only the key pair, never the passphrase; null
/// when none was stored.
fn signing(doc: &Map<String, Value>, key: &str) -> Value {
    match stored(doc, key) {
        Some(Value::Object(s)) => json!({"keypair": as_stored(s, "keypair")}),
        _ => Value::Null,
    }
}

const XET_CAS_URL: &str = "https://cas-server.xethub.hf.co";
const XET_TRANSFER_HOSTS: &[&str] = &["transfer.xethub.hf.co", "us.aws.cdn.hf.co"];

/// The read-only huggingface `xet` block (REQ-NEXUS-REPOS-116).
fn xet(doc: &Map<String, Value>) -> Value {
    let x = sub(doc, "xet");
    let cas = as_stored(x, "xetCasUrl");
    let hosts = as_stored(x, "xetTransferHostAllowList");
    json!({
        "enabled": as_stored(x, "enabled"),
        "xetCasUrlOrDefault": if cas.is_null() { json!(XET_CAS_URL) } else { cas.clone() },
        "xetTransferHostAllowListOrDefault":
            if hosts.is_null() { json!(XET_TRANSFER_HOSTS) } else { hosts.clone() },
        "xetCasUrl": cas,
        "xetTransferHostAllowList": hosts,
    })
}

fn require_auth(doc: &Map<String, Value>, key: &str) -> Value {
    block(sub(doc, key), &[("requireAuthentication", json!(false))])
}

/// The format blocks of `format`/`t` (REQ-NEXUS-REPOS-101..126).
fn format_blocks(
    format: &str,
    t: NexusType,
    doc: &Map<String, Value>,
) -> Vec<(&'static str, Value)> {
    use NexusType::{Group, Hosted, Proxy};
    match (format, t) {
        ("apt", Hosted) => vec![
            (
                "apt",
                block(sub(doc, "apt"), &[("distribution", Value::Null)]),
            ),
            ("aptSigning", signing(doc, "aptSigning")),
        ],
        ("apt", _) => vec![
            (
                "apt",
                block(
                    sub(doc, "apt"),
                    &[
                        ("distribution", Value::Null),
                        ("flat", json!(false)),
                        ("enforceDistribution", json!(false)),
                    ],
                ),
            ),
            ("aptSigning", signing(doc, "aptSigning")),
        ],
        ("maven2", Hosted | Proxy) => vec![(
            "maven",
            block(
                sub(doc, "maven"),
                &[
                    ("versionPolicy", json!("MIXED")),
                    ("layoutPolicy", json!("STRICT")),
                    ("contentDisposition", json!("ATTACHMENT")),
                ],
            ),
        )],
        ("raw", _) => vec![(
            "raw",
            block(
                sub(doc, "raw"),
                &[("contentDisposition", json!("ATTACHMENT"))],
            ),
        )],
        ("docker", Proxy) => vec![
            ("docker", connector(doc, "docker")),
            ("dockerProxy", docker_proxy(doc)),
        ],
        ("docker", _) => vec![("docker", connector(doc, "docker"))],
        ("oci", _) => {
            let mut v = vec![
                ("oci", connector(doc, "oci")),
                (
                    "cosign",
                    block(
                        sub(doc, "cosign"),
                        &[
                            ("enforcement", json!("NONE")),
                            ("identityRegex", Value::Null),
                            ("issuerRegex", Value::Null),
                        ],
                    ),
                ),
            ];
            if t == Proxy {
                v.push(("ociProxy", oci_proxy(doc)));
            }
            v
        }
        ("alpine", _) => vec![("alpineSigning", as_stored(doc, "alpineSigning"))],
        ("cargo", Proxy | Group) => vec![("cargo", require_auth(doc, "cargo"))],
        ("conan", Proxy) => vec![(
            "conanProxy",
            block(sub(doc, "conanProxy"), &[("conanVersion", json!("V2"))]),
        )],
        ("huggingface", Proxy) => vec![("xet", xet(doc))],
        ("npm", Proxy) => vec![(
            "npm",
            block(
                sub(doc, "npm"),
                &[("removeQuarantinedVersions", json!(false))],
            ),
        )],
        ("nuget", Proxy) => vec![(
            "nugetProxy",
            block(
                sub(doc, "nugetProxy"),
                &[
                    ("queryCacheItemMaxAge", Value::Null),
                    ("nugetVersion", json!("V3")),
                    ("symbolServerUrl", Value::Null),
                    ("allowAnonymousSymbolAccess", json!(true)),
                ],
            ),
        )],
        ("pypi", Proxy) => vec![(
            "pypi",
            block(
                sub(doc, "pypi"),
                &[
                    ("suffix", json!("/simple")),
                    ("removeQuarantinedVersions", json!(false)),
                ],
            ),
        )],
        ("swift", Proxy) => vec![("swift", require_auth(doc, "swift"))],
        ("terraform", Hosted) => vec![("terraformSigning", as_stored(doc, "terraformSigning"))],
        ("terraform", _) => vec![("terraform", require_auth(doc, "terraform"))],
        ("yum", Hosted) => vec![(
            "yum",
            block(
                sub(doc, "yum"),
                &[
                    ("repodataDepth", Value::Null),
                    ("deployPolicy", Value::Null),
                ],
            ),
        )],
        ("yum", _) if stored(doc, "yumSigning").is_some() => {
            vec![("yumSigning", signing(doc, "yumSigning"))]
        }
        _ => vec![],
    }
}

/// The full configuration document of one repository.
pub fn render(src: &Source<'_>) -> Value {
    let doc = src.document;
    let mut out = Map::new();
    out.insert("name".into(), json!(src.name));
    out.insert("url".into(), json!(src.url));
    out.insert("online".into(), json!(src.online));
    out.insert("storage".into(), storage(src));

    match src.kind {
        NexusType::Hosted => {
            out.insert("cleanup".into(), as_stored(doc, "cleanup"));
            let component = if src.format == "ansiblegalaxy" {
                Value::Null
            } else {
                block(
                    sub(doc, "component"),
                    &[("proprietaryComponents", json!(false))],
                )
            };
            out.insert("component".into(), component);
        }
        NexusType::Proxy => {
            // yum proxies have neither cleanup nor routing rules.
            if src.format != "yum" {
                out.insert("cleanup".into(), as_stored(doc, "cleanup"));
                out.insert("routingRuleName".into(), as_stored(doc, "routingRuleName"));
            }
            out.insert("proxy".into(), proxy_block(src));
            out.insert("negativeCache".into(), negative_cache(doc));
            out.insert("httpClient".into(), http_client(doc));
        }
        NexusType::Group => {
            out.insert(
                "group".into(),
                block(sub(doc, "group"), &[("memberNames", json!([]))]),
            );
        }
    }
    for (k, v) in format_blocks(src.format, src.kind, doc) {
        out.insert(k.into(), v);
    }
    out.insert("format".into(), json!(src.format));
    out.insert("type".into(), json!(src.kind.as_str()));
    Value::Object(out)
}

/// The summary `GET /v1/repositories[/{name}]` lists: `attributes` is the
/// proxy's remote URL, `{}` otherwise.
pub fn summary(src: &Source<'_>, size: Option<i64>) -> Value {
    let attributes = match (src.kind, src.remote_url) {
        (NexusType::Proxy, Some(u)) => json!({"proxy": {"remoteUrl": u}}),
        _ => json!({}),
    };
    let mut out = json!({
        "name": src.name,
        "format": src.format,
        "type": src.kind.as_str(),
        "url": src.url,
        "online": src.online,
        "attributes": attributes,
    });
    if let Some(size) = size {
        out["size"] = json!(size);
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::super::native_sync;
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn keys(v: &Value) -> Vec<String> {
        let mut k: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    }

    fn src<'a>(doc: &'a Map<String, Value>, format: &'a str, kind: NexusType) -> Source<'a> {
        Source {
            name: "r1",
            url: "http://h/repository/r1".into(),
            format,
            kind,
            online: true,
            blob_store: "default",
            remote_url: None,
            document: doc,
        }
    }

    /// The minimal bodies of the conformance round trips.
    fn minimal(kind: NexusType) -> Map<String, Value> {
        let v = match kind {
            NexusType::Hosted => json!({"name": "r1", "online": true,
                "storage": {"blobStoreName": "default", "strictContentTypeValidation": true,
                            "writePolicy": "allow"}}),
            NexusType::Proxy => json!({"name": "r1", "online": true,
                "storage": {"blobStoreName": "default", "strictContentTypeValidation": true},
                "proxy": {"remoteUrl": "https://example.com/", "contentMaxAge": 1440,
                          "metadataMaxAge": 1440},
                "negativeCache": {"enabled": true, "timeToLive": 1440},
                "httpClient": {"blocked": false, "autoBlock": true}}),
            NexusType::Group => json!({"name": "r1", "online": true,
                "storage": {"blobStoreName": "default", "strictContentTypeValidation": true},
                "group": {"memberNames": ["m"]}}),
        };
        obj(v)
    }

    fn render_body(body: &Map<String, Value>, format: &str, kind: NexusType) -> Value {
        let doc = side_document(body);
        render(&src(&doc, format, kind))
    }

    /// A body with `extra` merged in, normalized like the handlers do.
    fn render_fmt(format: &str, kind: NexusType, extra: Value) -> Value {
        let mut body = minimal(kind);
        for (k, v) in obj(extra) {
            body.insert(k, v);
        }
        let mut doc = side_document(&body);
        normalize_format(&mut doc, format, kind);
        render(&src(&doc, format, kind))
    }

    #[test]
    fn request_aliases_fold_into_the_read_keys() {
        let v = render_fmt(
            "npm",
            NexusType::Proxy,
            json!({"npm": {"removeQuarantined": false}}),
        );
        assert_eq!(v["npm"], json!({"removeQuarantinedVersions": false}));
        let v = render_fmt(
            "pypi",
            NexusType::Proxy,
            json!({"pypi": {"indexPath": "/idx"}}),
        );
        assert_eq!(
            v["pypi"],
            json!({"suffix": "/idx", "removeQuarantinedVersions": false})
        );
        let v = render_fmt(
            "maven2",
            NexusType::Group,
            json!({"group": {"memberNames": ["a", "b"], "writableMember": "a"}}),
        );
        assert_eq!(v["group"], json!({"memberNames": ["a", "b"]}));
    }

    #[test]
    fn nuget_yum_apt_defaults_and_secrets() {
        let v = render_fmt(
            "nuget",
            NexusType::Proxy,
            json!({"nugetProxy": {"nugetVersion": "V3"}}),
        );
        assert_eq!(v["nugetProxy"]["queryCacheItemMaxAge"], Value::Null);
        let v = render_fmt(
            "nuget",
            NexusType::Proxy,
            json!({"nugetProxy": {"nugetVersion": "V2",
                "symbolServerUrl": "https://symbols.example.org/"}}),
        );
        assert_eq!(
            v["nugetProxy"]["symbolServerUrl"],
            "https://symbols.example.org"
        );
        let v = render_fmt(
            "yum",
            NexusType::Hosted,
            json!({"yum": {}, "yumSigning": {"keypair": "k", "passphrase": "p"}}),
        );
        assert_eq!(
            v["yum"],
            json!({"repodataDepth": null, "deployPolicy": null})
        );
        assert!(v.get("yumSigning").is_none());
        let v = render_fmt(
            "yum",
            NexusType::Group,
            json!({"yumSigning": {"keypair": "gk", "passphrase": "gp"}}),
        );
        assert_eq!(v["yumSigning"], json!({"keypair": "gk"}));
        let v = render_fmt(
            "apt",
            NexusType::Hosted,
            json!({"apt": {"distribution": "d"},
                "aptSigning": {"keypair": "k", "passphrase": "secret"}}),
        );
        assert_eq!(v["aptSigning"], json!({"keypair": "k"}));
        let v = render_fmt("apt", NexusType::Proxy, json!({"apt": {"flat": false}}));
        assert_eq!(v["aptSigning"], Value::Null);
        let v = render_fmt("raw", NexusType::Group, json!({}));
        assert_eq!(v["storage"]["writePolicy"], "ALLOW");
    }

    #[test]
    fn oci_proxy_and_cosign() {
        let v = render_fmt(
            "oci",
            NexusType::Proxy,
            json!({"oci": {"v1Enabled": false, "forceBasicAuth": false}}),
        );
        assert_eq!(
            v["ociProxy"],
            json!({"indexType": "REGISTRY", "indexUrl": null, "cacheForeignLayers": null,
                   "foreignLayerUrlWhitelist": null})
        );
        assert!(v.get("dockerProxy").is_none());
        let v = render_fmt(
            "oci",
            NexusType::Hosted,
            json!({"cosign": {"enforcement": "NONE", "identityRegex": "x", "issuerRegex": "y"}}),
        );
        assert_eq!(
            v["cosign"],
            json!({"enforcement": "NONE", "identityRegex": null, "issuerRegex": null})
        );
    }

    #[test]
    fn ecr_secret_is_sealed_and_the_key_id_masked() {
        let mut body = minimal(NexusType::Proxy);
        body.insert(
            "dockerProxy".into(),
            json!({"indexType": "REGISTRY", "ecrAuth": {"enabled": true,
                "accessKeyId": "AKIAIOSFODNN7EXAMPLE", "secretAccessKey": "wJalrXUtnFEMI",
                "sessionToken": "tok", "awsRegion": "eu-west-1", "registryId": "1"}}),
        );
        let mut doc = side_document(&body);
        seal_ecr_secret(&mut doc, "unit-test-key");
        let stored = doc["dockerProxy"]["ecrAuth"].to_string();
        assert!(!stored.contains("wJalrXUtnFEMI") && !stored.contains("\"tok\""));
        assert!(doc["dockerProxy"]["ecrAuth"]["secretEnc"].is_string());
        let v = render(&src(&doc, "docker", NexusType::Proxy));
        assert_eq!(
            v["dockerProxy"]["ecrAuth"],
            json!({"enabled": true, "awsRegion": "eu-west-1", "registryId": "1",
                   "accessKeyId": "****************MPLE"})
        );
    }

    #[test]
    fn side_document_drops_derived_keys_and_uppercases_write_policy() {
        let body = obj(
            json!({"name": "x", "format": "raw", "type": "hosted", "url": "u",
            "online": true, "storage": {"blobStoreName": "default", "writePolicy": "allow_once"}}),
        );
        let doc = side_document(&body);
        assert_eq!(doc.keys().collect::<Vec<_>>(), ["online", "storage"]);
        assert_eq!(doc["storage"]["writePolicy"], "ALLOW_ONCE");
        assert_eq!(blob_store_of(&body), "default");
        assert_eq!(blob_store_of(&Map::new()), "default");
    }

    #[test]
    fn raw_hosted_matches_the_production_shape() {
        let body = obj(json!({"name": "tools", "online": true,
            "storage": {"blobStoreName": "default", "strictContentTypeValidation": false,
                        "writePolicy": "allow"}}));
        let doc = side_document(&body);
        let mut s = src(&doc, "raw", NexusType::Hosted);
        s.name = "tools";
        s.url = "https://nexus.example.com/repository/tools".into();
        let expected = json!({"name":"tools","url":"https://nexus.example.com/repository/tools",
            "online":true,"storage":{"blobStoreName":"default","strictContentTypeValidation":false,
            "writePolicy":"ALLOW"},"cleanup":null,"component":{"proprietaryComponents":false},
            "raw":{"contentDisposition":"ATTACHMENT"},"format":"raw","type":"hosted"});
        assert_eq!(render(&s), expected);
    }

    /// Formats without a format block render exactly the common keys
    /// (REQ-NEXUS-REPOS-106, 108, 109, 113, 114, 119, 121..123).
    #[test]
    fn formats_without_a_block_render_exactly_the_common_keys() {
        let hosted = [
            "cleanup",
            "component",
            "format",
            "name",
            "online",
            "storage",
            "type",
            "url",
        ];
        let proxy = [
            "cleanup",
            "format",
            "httpClient",
            "name",
            "negativeCache",
            "online",
            "proxy",
            "routingRuleName",
            "storage",
            "type",
            "url",
        ];
        let group = [
            "format", "group", "name", "online", "storage", "type", "url",
        ];
        for f in [
            "ansiblegalaxy",
            "cocoapods",
            "composer",
            "gitlfs",
            "go",
            "p2",
            "pub",
            "r",
            "rubygems",
            "helm",
            "conda",
        ] {
            let v = render_body(&minimal(NexusType::Hosted), f, NexusType::Hosted);
            assert_eq!(keys(&v), hosted, "{f} hosted");
            let v = render_body(&minimal(NexusType::Proxy), f, NexusType::Proxy);
            assert_eq!(keys(&v), proxy, "{f} proxy");
            let v = render_body(&minimal(NexusType::Group), f, NexusType::Group);
            assert_eq!(keys(&v), group, "{f} group");
        }
        let v = render_body(
            &minimal(NexusType::Hosted),
            "ansiblegalaxy",
            NexusType::Hosted,
        );
        assert_eq!(v["component"], Value::Null);
        let v = render_body(&minimal(NexusType::Hosted), "go", NexusType::Hosted);
        assert_eq!(v["component"], json!({"proprietaryComponents": false}));
        assert_eq!(v["storage"]["writePolicy"], "ALLOW");
    }

    #[test]
    fn the_common_type_blocks() {
        let v = render(&src(&Map::new(), "go", NexusType::Hosted));
        assert_eq!(v["storage"]["writePolicy"], "ALLOW_ONCE");
        let v = render_body(&minimal(NexusType::Proxy), "yum", NexusType::Proxy);
        assert!(v.get("cleanup").is_none() && v.get("routingRuleName").is_none());
        assert!(v.get("proxy").is_some() && v.get("httpClient").is_some());
        let v = render_body(&minimal(NexusType::Proxy), "helm", NexusType::Proxy);
        assert_eq!(v["proxy"]["preserveEncodedCharacters"], false);
        assert_eq!(v["httpClient"]["connection"]["useTrustStore"], false);
        assert_eq!(v["httpClient"]["authentication"], Value::Null);
        assert!(v["storage"].get("writePolicy").is_none());
        let v = render_body(&minimal(NexusType::Proxy), "maven2", NexusType::Proxy);
        assert_eq!(v["storage"]["writePolicy"], "ALLOW");
        let mut g = minimal(NexusType::Group);
        g["storage"]["writePolicy"] = json!("ALLOW");
        let v = render_body(&g, "npm", NexusType::Group);
        assert!(v["storage"].get("writePolicy").is_none());
        // The raw group reports ALLOW (REQ-NEXUS-FMT-A-008).
        let v = render_body(&minimal(NexusType::Group), "raw", NexusType::Group);
        assert_eq!(v["storage"]["writePolicy"], "ALLOW");
        assert_eq!(v["group"], json!({"memberNames": ["m"]}));
    }

    #[test]
    fn unknown_keys_are_not_echoed() {
        let mut body = minimal(NexusType::Hosted);
        body.insert("bogus".into(), json!(1));
        body["storage"]["extra"] = json!(true);
        let v = render_body(&body, "go", NexusType::Hosted);
        assert!(v.get("bogus").is_none());
        assert!(v["storage"].get("extra").is_none());
    }

    #[test]
    fn native_remote_url_wins() {
        let doc = side_document(&minimal(NexusType::Proxy));
        let mut s = src(&doc, "raw", NexusType::Proxy);
        s.remote_url = Some("https://native/");
        assert_eq!(render(&s)["proxy"]["remoteUrl"], "https://native/");
        let v = summary(&s, Some(0));
        assert_eq!(v["attributes"]["proxy"]["remoteUrl"], "https://native/");
    }

    #[test]
    fn format_defaults() {
        let p = minimal(NexusType::Proxy);
        let g = minimal(NexusType::Group);
        let h = minimal(NexusType::Hosted);
        let at = |b: &Map<String, Value>, f: &str, t: NexusType, k: &str| {
            render_body(b, f, t)[k].clone()
        };
        use NexusType::{Group, Hosted, Proxy};
        assert_eq!(
            at(&p, "cargo", Proxy, "cargo"),
            json!({"requireAuthentication": false})
        );
        assert_eq!(
            at(&g, "cargo", Group, "cargo"),
            json!({"requireAuthentication": false})
        );
        assert_eq!(
            at(&p, "conan", Proxy, "conanProxy"),
            json!({"conanVersion": "V2"})
        );
        assert_eq!(
            at(&p, "huggingface", Proxy, "xet"),
            json!({"enabled":null,"xetCasUrl":null,"xetTransferHostAllowList":null,
                   "xetCasUrlOrDefault":"https://cas-server.xethub.hf.co",
                   "xetTransferHostAllowListOrDefault":["transfer.xethub.hf.co","us.aws.cdn.hf.co"]})
        );
        assert_eq!(
            at(&p, "npm", Proxy, "npm"),
            json!({"removeQuarantinedVersions": false})
        );
        assert_eq!(
            at(&p, "pypi", Proxy, "pypi"),
            json!({"suffix": "/simple", "removeQuarantinedVersions": false})
        );
        assert_eq!(
            at(&p, "swift", Proxy, "swift"),
            json!({"requireAuthentication": false})
        );
        assert_eq!(
            at(&p, "terraform", Proxy, "terraform"),
            json!({"requireAuthentication": false})
        );
        assert_eq!(
            at(&g, "terraform", Group, "terraform"),
            json!({"requireAuthentication": false})
        );
        assert_eq!(
            at(&g, "raw", Group, "raw"),
            json!({"contentDisposition": "ATTACHMENT"})
        );
        assert_eq!(at(&h, "alpine", Hosted, "alpineSigning"), Value::Null);

        let mut n = p.clone();
        n.insert(
            "nugetProxy".into(),
            json!({"queryCacheItemMaxAge": 60, "nugetVersion": "V2"}),
        );
        assert_eq!(
            at(&n, "nuget", Proxy, "nugetProxy"),
            json!({"queryCacheItemMaxAge":60,"nugetVersion":"V2","symbolServerUrl":null,
                   "allowAnonymousSymbolAccess":true})
        );
        let mut m = p.clone();
        m.insert(
            "maven".into(),
            json!({"versionPolicy": "RELEASE", "layoutPolicy": "PERMISSIVE"}),
        );
        assert_eq!(
            at(&m, "maven2", Proxy, "maven"),
            json!({"versionPolicy":"RELEASE","layoutPolicy":"PERMISSIVE","contentDisposition":"ATTACHMENT"})
        );
        assert!(render_body(&g, "maven2", Group).get("maven").is_none());
        let mut a = p.clone();
        a.insert(
            "apt".into(),
            json!({"distribution": "/", "flat": true, "enforceDistribution": null}),
        );
        assert_eq!(
            at(&a, "apt", Proxy, "apt"),
            json!({"distribution":"/","flat":true,"enforceDistribution":false})
        );
        assert_eq!(at(&a, "apt", Proxy, "aptSigning"), Value::Null);
        let mut y = h.clone();
        y.insert(
            "yum".into(),
            json!({"repodataDepth": 9, "deployPolicy": "PERMISSIVE"}),
        );
        assert_eq!(
            at(&y, "yum", Hosted, "yum"),
            json!({"repodataDepth": 9, "deployPolicy": "PERMISSIVE"})
        );
    }

    #[test]
    fn docker_and_oci_blocks() {
        use NexusType::{Hosted, Proxy};
        let mut h = minimal(Hosted);
        h.insert(
            "docker".into(),
            json!({"v1Enabled": false, "forceBasicAuth": true}),
        );
        h["storage"]["latestPolicy"] = json!(true);
        let v = render_body(&h, "docker", Hosted);
        assert_eq!(
            v["docker"],
            json!({"v1Enabled":false,"forceBasicAuth":true,"httpPort":null,"httpsPort":null,
                   "subdomain":null,"pathEnabled":null})
        );
        assert_eq!(
            v["storage"],
            json!({"blobStoreName":"default","strictContentTypeValidation":true,
                   "writePolicy":"ALLOW","latestPolicy":false})
        );
        let mut p = minimal(Proxy);
        p.insert(
            "docker".into(),
            json!({"v1Enabled": false, "forceBasicAuth": true}),
        );
        p.insert(
            "dockerProxy".into(),
            json!({"indexType": "REGISTRY", "cacheForeignLayers": true}),
        );
        let v = render_body(&p, "docker", Proxy);
        assert_eq!(v["dockerProxy"]["indexUrl"], Value::Null);
        assert_eq!(v["dockerProxy"]["foreignLayerUrlWhitelist"], json!([]));
        assert_eq!(v["dockerProxy"]["cacheForeignLayers"], true);
        assert!(v["storage"].get("latestPolicy").is_none());

        let mut o = minimal(Hosted);
        o.insert(
            "oci".into(),
            json!({"v1Enabled": false, "forceBasicAuth": true}),
        );
        let v = render_body(&o, "oci", Hosted);
        assert_eq!(v["oci"]["httpPort"], Value::Null);
        assert_eq!(
            v["cosign"],
            json!({"enforcement":"NONE","identityRegex":null,"issuerRegex":null})
        );
        assert_eq!(v["storage"]["latestPolicy"], false);
    }

    #[test]
    fn signing_keys_read_back_as_stored() {
        let key =
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\nabc\n-----END PGP PRIVATE KEY BLOCK-----\n";
        let mut h = minimal(NexusType::Hosted);
        h.insert("apt".into(), json!({"distribution": "jammy"}));
        h.insert("aptSigning".into(), json!({"keypair": key}));
        let v = render_body(&h, "apt", NexusType::Hosted);
        assert_eq!(v["apt"], json!({"distribution": "jammy"}));
        assert_eq!(v["aptSigning"]["keypair"], key);
        let mut t = minimal(NexusType::Hosted);
        t.insert("terraformSigning".into(), json!({"keypair": key}));
        let v = render_body(&t, "terraform", NexusType::Hosted);
        assert_eq!(v["terraformSigning"]["keypair"], key);
        assert!(v.get("terraform").is_none());
    }

    #[test]
    fn proxy_secrets_never_render() {
        let mut p = minimal(NexusType::Proxy);
        p["httpClient"]["authentication"] =
            json!({"type": "username", "username": "u", "password": "s3cret"});
        let mut doc = side_document(&p);
        native_sync::take_upstream_auth(&mut doc);
        let v = render(&src(&doc, "raw", NexusType::Proxy));
        assert_eq!(
            v["httpClient"]["authentication"],
            json!({"type": "username", "username": "u"})
        );
        assert!(!v.to_string().contains("s3cret"));
    }

    /// REQ-NEXUS-FMT-B-044: ntlm round-trips username/ntlmHost/ntlmDomain,
    /// does not require host or domain, and never returns the password.
    #[test]
    fn ntlm_authentication_round_trips_without_password() {
        for (given, host, domain) in [
            (
                json!({"type": "ntlm", "username": "nu", "password": "np",
                       "ntlmHost": "wk1", "ntlmDomain": "dom1"}),
                json!("wk1"),
                json!("dom1"),
            ),
            (
                json!({"type": "ntlm", "username": "nu", "password": "np"}),
                Value::Null,
                Value::Null,
            ),
        ] {
            let mut p = minimal(NexusType::Proxy);
            p["httpClient"]["authentication"] = given;
            let mut doc = side_document(&p);
            native_sync::take_upstream_auth(&mut doc);
            let v = render(&src(&doc, "r", NexusType::Proxy));
            let a = &v["httpClient"]["authentication"];
            assert_eq!(a["type"], "ntlm");
            assert_eq!(a["username"], "nu");
            assert_eq!(a.get("ntlmHost").cloned().unwrap_or(Value::Null), host);
            assert_eq!(a.get("ntlmDomain").cloned().unwrap_or(Value::Null), domain);
            assert!(a.get("password").is_none());
            assert!(!v.to_string().contains("\"np\""));
        }
    }

    /// Every format and repository type covered by the compatibility model
    /// renders a document that reads back identically through the same path
    /// (REQ-NEXUS-REPOS-040).
    #[test]
    fn rendered_documents_round_trip_for_every_format_and_type() {
        let cases: &[(&str, NexusType)] = &[
            ("apt", NexusType::Proxy),
            ("cargo", NexusType::Proxy),
            ("docker", NexusType::Hosted),
            ("docker", NexusType::Proxy),
            ("docker", NexusType::Group),
            ("helm", NexusType::Proxy),
            ("maven2", NexusType::Hosted),
            ("maven2", NexusType::Proxy),
            ("maven2", NexusType::Group),
            ("npm", NexusType::Hosted),
            ("npm", NexusType::Proxy),
            ("nuget", NexusType::Hosted),
            ("nuget", NexusType::Proxy),
            ("nuget", NexusType::Group),
            ("pypi", NexusType::Hosted),
            ("pypi", NexusType::Proxy),
            ("pypi", NexusType::Group),
            ("raw", NexusType::Hosted),
            ("raw", NexusType::Proxy),
        ];
        for &(format, kind) in cases {
            let rendered = render_fmt(format, kind, json!({}));
            let format = rendered["format"].as_str().unwrap().to_string();
            let kind = NexusType::parse(rendered["type"].as_str().unwrap()).unwrap();
            let mut body = rendered.as_object().unwrap().clone();
            body.remove("format");
            body.remove("type");
            let url = body.remove("url").unwrap();
            let mut doc = side_document(&body);
            native_sync::take_upstream_auth(&mut doc);
            let blob = blob_store_of(&body);
            let s = Source {
                name: rendered["name"].as_str().unwrap(),
                url: url.as_str().unwrap().to_string(),
                format: &format,
                kind,
                online: rendered["online"].as_bool().unwrap(),
                blob_store: &blob,
                remote_url: rendered["proxy"]["remoteUrl"].as_str(),
                document: &doc,
            };
            assert_eq!(render(&s), rendered, "{format}/{kind:?}");
        }
    }

    #[test]
    fn summary_shapes() {
        let doc = Map::new();
        let mut s = src(&doc, "raw", NexusType::Proxy);
        s.remote_url = Some("https://up");
        let v = summary(&s, Some(0));
        assert_eq!(
            keys(&v),
            [
                "attributes",
                "format",
                "name",
                "online",
                "size",
                "type",
                "url"
            ]
        );
        assert_eq!(v["attributes"]["proxy"]["remoteUrl"], "https://up");
        let v = summary(&src(&doc, "raw", NexusType::Hosted), None);
        assert_eq!(v["attributes"], json!({}));
        assert!(v.get("size").is_none());
    }
}
