//! Optional, operator-supplied research metadata. Never infer a vendor
//! severity from CVSS or let a user-created issue claim a vendor rating.
use super::{findings, view::IssueView};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io::Read, sync::LazyLock};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Research {
    pub jfrog_research_severity: String,
    short_description: String,
    full_description: String,
    remediation: String,
}

#[derive(Default)]
pub(crate) struct Catalog(HashMap<String, Research>);

pub(crate) static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let Some(path) = std::env::var_os("ARSENAL_XRAY_RESEARCH_FILE") else {
        return Catalog::default();
    };
    if let Some(catalog) = std::fs::File::open(path).ok().and_then(Catalog::read) {
        catalog
    } else {
        tracing::warn!("Cannot load Xray research catalog; omitting vendor-specific fields");
        Catalog::default()
    }
});

impl Catalog {
    pub(crate) fn read(reader: impl Read) -> Option<Self> {
        #[derive(Deserialize)]
        struct Record {
            cve: String,
            research: Research,
        }
        const LIMIT: u64 = 16 * 1024 * 1024;
        let mut bytes = Vec::new();
        reader.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > LIMIT {
            return None;
        }
        let mut catalog = HashMap::new();
        let cve_format = regex::Regex::new(r"^CVE-[0-9]{4}-[0-9]{4,}$").ok()?;
        for Record { cve, research } in serde_json::from_slice::<Vec<Record>>(&bytes).ok()? {
            if !cve_format.is_match(&cve)
                || !matches!(
                    research.jfrog_research_severity.as_str(),
                    "Low" | "Medium" | "High" | "Critical"
                )
                || research.short_description.trim().is_empty()
                || research.full_description.trim().is_empty()
                || research.remediation.trim().is_empty()
                || catalog.insert(cve, research).is_some()
            {
                return None;
            }
        }
        Some(Self(catalog))
    }

    pub(crate) fn get(&self, issue: &IssueView) -> Option<&Research> {
        if issue.provider != findings::PROVIDER {
            return None;
        }
        let cves = issue.cves();
        let [cve] = cves.as_slice() else {
            return None;
        };
        self.0.get(cve)
    }
}

#[cfg(test)]
pub(crate) fn fixture() -> Catalog {
    let record = serde_json::json!({"cve":"CVE-2099-1234","research":{
        "jfrog_research_severity":"Critical","short_description":"Fixture",
        "full_description":"Synthetic test assessment","remediation":"Upgrade the test package"
    }});
    let parse = |records: serde_json::Value| Catalog::read(records.to_string().as_bytes());
    assert!(parse(serde_json::json!([record, record])).is_none());
    parse(serde_json::json!([record])).unwrap()
}
