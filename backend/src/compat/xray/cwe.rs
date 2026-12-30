//! The CWE catalogue behind the graph scan's `cwe_details`
//! (REQ-XRAY-DATA-071): names and descriptions of MITRE's CWE list, research
//! view 1000, as a built-in asset (`data/gen-cwe.sh`; attribution in
//! `THIRD_PARTY_NOTICES`).

use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

use serde::Deserialize;

/// The gzipped catalogue asset.
const CATALOGUE_GZ: &[u8] = include_bytes!("data/cwe.json.gz");

/// One weakness.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Weakness {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

fn catalogue() -> &'static HashMap<String, Weakness> {
    static CAT: OnceLock<HashMap<String, Weakness>> = OnceLock::new();
    CAT.get_or_init(|| {
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(CATALOGUE_GZ)
            .read_to_end(&mut raw)
            .expect("CWE catalogue asset is gzip");
        let all: Vec<Weakness> = serde_json::from_slice(&raw).expect("CWE catalogue asset is JSON");
        all.into_iter().map(|w| (w.id.clone(), w)).collect()
    })
}

/// The weakness `id` (`CWE-1321`, any case); `None` for ids MITRE does not
/// list (`NVD-CWE-noinfo`, deprecated entries).
pub fn find(id: &str) -> Option<&'static Weakness> {
    catalogue().get(&id.trim().to_ascii_uppercase())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_weaknesses_have_a_name_and_description() {
        let w = find("CWE-1321").expect("prototype pollution is catalogued");
        assert_eq!(
            w.name,
            "Improperly Controlled Modification of Object Prototype Attributes"
        );
        assert!(!w.description.is_empty());
        assert_eq!(find("cwe-770").map(|w| w.id.as_str()), Some("CWE-770"));
    }

    #[test]
    fn unlisted_ids_are_absent() {
        assert!(find("NVD-CWE-noinfo").is_none());
        assert!(find("CWE-999999").is_none());
    }

    #[test]
    fn the_catalogue_is_the_research_view() {
        assert!(catalogue().len() > 900);
    }
}
