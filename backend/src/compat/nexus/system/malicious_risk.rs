//! `GET /v1/malicious-risk/enabledRegistries` and
//! `GET /v1/malicious-risk/risk-on-disk` (REQ-NEXUS-SYSTEM-032).
//!
//! `enabledRegistries` is a fixed map in Nexus: the upstream registries per
//! format whose proxies the malicious-risk check covers. `risk-on-disk`
//! counts the components flagged as malicious per repository; the fork's
//! equivalent is its proxy quarantine, so the counts are the live artifacts
//! whose `quarantine_status` is `flagged`, only repositories with at least one.

use std::collections::BTreeMap;

use arsenal_store::StorePool;
use axum::{extract::State, response::Response, routing::get, Router};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json;
use crate::models::repository::DELETING_PREFIX;

pub const ENABLED_REGISTRIES: &str = "/service/rest/v1/malicious-risk/enabledRegistries";
pub const RISK_ON_DISK: &str = "/service/rest/v1/malicious-risk/risk-on-disk";

/// Nexus's map, format → upstream registry URLs.
const REGISTRIES: &[(&str, &[&str])] = &[
    (
        "apt",
        &[
            "http://deb.debian.org/debian",
            "http://archive.ubuntu.com/ubuntu",
        ],
    ),
    ("cargo", &["https://index.crates.io", "https://crates.io"]),
    ("cocoapods", &["https://cdn.cocoapods.org"]),
    (
        "composer",
        &["https://packagist.org", "https://repo.packagist.org"],
    ),
    (
        "conan",
        &["https://center.conan.io", "https://center2.conan.io"],
    ),
    (
        "conda",
        &["https://conda.anaconda.org", "https://repo.anaconda.com"],
    ),
    ("cran", &["https://cran.r-project.org"]),
    (
        "docker",
        &[
            "https://registry-1.docker.io",
            "https://index.docker.io",
            "https://ghcr.io",
            "https://quay.io",
        ],
    ),
    ("go", &["https://proxy.golang.org"]),
    ("helm", &["https://charts.helm.sh/stable"]),
    ("hugging face", &["https://huggingface.co"]),
    (
        "maven2",
        &[
            "https://repo1.maven.org/maven2",
            "https://repo.maven.apache.org/maven2",
        ],
    ),
    (
        "npm",
        &["https://registry.npmjs.org", "https://registry.yarnpkg.com"],
    ),
    (
        "nuget",
        &[
            "https://api.nuget.org/v3/index.json",
            "https://www.nuget.org/api/v2",
        ],
    ),
    ("p2", &["https://download.eclipse.org"]),
    (
        "pypi",
        &["https://pypi.org", "https://files.pythonhosted.org"],
    ),
    (
        "rpm",
        &[
            "https://mirrors.fedoraproject.org",
            "https://dl.rockylinux.org",
        ],
    ),
    (
        "rubygems",
        &["https://rubygems.org", "https://index.rubygems.org"],
    ),
];

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(ENABLED_REGISTRIES, get(enabled_registries))
        .route(RISK_ON_DISK, get(risk_on_disk))
}

fn registries() -> Value {
    let map: Map<String, Value> = REGISTRIES
        .iter()
        .map(|(f, urls)| (f.to_string(), json!(urls)))
        .collect();
    Value::Object(map)
}

fn risk_document(counts: BTreeMap<String, i64>) -> Value {
    let total: i64 = counts.values().sum();
    json!({
        "totalCount": total,
        "hdsExceptionThrown": false,
        "countsByRepository": counts,
    })
}

async fn flagged_counts(db: &StorePool) -> Result<BTreeMap<String, i64>, arsenal_store::Error> {
    let rows: Vec<(String, i64)> = arsenal_store::query_as(
        "SELECT r.key, count(*) FROM artifacts a JOIN repositories r ON r.id = a.repository_id \
         WHERE NOT a.is_deleted AND a.quarantine_status = 'flagged' \
           AND NOT starts_with(r.key, $1) \
         GROUP BY r.key",
    )
    .bind(DELETING_PREFIX)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().filter(|(_, n)| *n > 0).collect())
}

async fn enabled_registries() -> Response {
    json::pretty(&registries())
}

async fn risk_on_disk(State(state): State<SharedState>, _user: NexusUser) -> NexusResult<Response> {
    let counts = flagged_counts(&state.db)
        .await
        .map_err(|e| NexusError::server_text(e.to_string()))?;
    Ok(json::pretty(&risk_document(counts)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registries_are_keyed_by_the_eighteen_formats() {
        let v = registries();
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "apt",
                "cargo",
                "cocoapods",
                "composer",
                "conan",
                "conda",
                "cran",
                "docker",
                "go",
                "helm",
                "hugging face",
                "maven2",
                "npm",
                "nuget",
                "p2",
                "pypi",
                "rpm",
                "rubygems"
            ]
        );
        for (_, urls) in v.as_object().unwrap() {
            let urls = urls.as_array().unwrap();
            assert!(!urls.is_empty());
            assert!(urls.iter().all(|u| u.as_str().unwrap().starts_with("http")));
        }
        for (f, u) in [
            ("npm", "https://registry.npmjs.org"),
            ("pypi", "https://pypi.org"),
            ("maven2", "https://repo1.maven.org/maven2"),
            ("docker", "https://registry-1.docker.io"),
        ] {
            assert!(v[f].as_array().unwrap().contains(&json!(u)), "{f}");
        }
    }

    #[test]
    fn risk_total_is_the_sum() {
        let empty = risk_document(BTreeMap::new());
        assert_eq!(
            empty,
            json!({"totalCount":0,"hdsExceptionThrown":false,"countsByRepository":{}})
        );
        let doc = risk_document(BTreeMap::from([("a".into(), 2), ("b".into(), 3)]));
        assert_eq!(doc["totalCount"], 5);
        assert_eq!(doc["countsByRepository"]["b"], 3);
    }

    #[test]
    fn enabled_registries_needs_nexus_admin() {
        use crate::compat::nexus::authz::ENDPOINTS;
        let row = ENDPOINTS
            .iter()
            .find(|e| e.method == "GET" && e.pattern == ENABLED_REGISTRIES)
            .expect("authz row");
        assert_eq!(row.permission, Some("nexus:*"));
    }
}
