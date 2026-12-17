//! The task type catalogue of `/v1/tasks` (REQ-NEXUS-SYSTEM-005, 034, 035,
//! 036).
//!
//! - **Offered** types: the 43 templates Nexus 3.97.2 Community lists under
//!   `GET /v1/tasks/templates`, captured from the reference install into
//!   `task_templates.json` (names, form fields and defaults verbatim).
//! - **Internal** types: the ones Nexus schedules itself. Their template
//!   answers `204`, and creating one is refused after its own properties
//!   are checked.
//! - Everything else (licensed features included) is unknown.

use std::sync::OnceLock;

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

/// A JSON object that keeps its key order (the workspace builds
/// `serde_json` without `preserve_order`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ordered<V>(pub Vec<(String, V)>);

impl<V: Serialize> Serialize for Ordered<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Ordered<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visit<V>(std::marker::PhantomData<V>);
        impl<'de, V: Deserialize<'de>> de::Visitor<'de> for Visit<V> {
            type Value = Ordered<V>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(entry) = a.next_entry()? {
                    out.push(entry);
                }
                Ok(Ordered(out))
            }
        }
        d.deserialize_map(Visit(std::marker::PhantomData))
    }
}

/// One form field of a template (`FormFieldXO`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormField {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub label: Option<String>,
    pub help_text: Option<String>,
    pub required: bool,
    pub initial_value: Option<String>,
    pub min_value: Option<String>,
    pub max_value: Option<String>,
    pub regex_validation: Option<String>,
    pub store_api: Option<String>,
    pub store_filters: Option<Ordered<String>>,
}

/// `TaskTemplateXO`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    pub alert_email: Option<String>,
    pub notification_condition: String,
    pub frequency: serde_json::Value,
    pub properties: Ordered<String>,
    pub form_fields: Vec<FormField>,
    pub concurrent_run: bool,
}

/// The offered templates, in the reference install's order.
pub fn templates() -> &'static [Template] {
    static T: OnceLock<Vec<Template>> = OnceLock::new();
    T.get_or_init(|| {
        serde_json::from_str(include_str!("task_templates.json"))
            .expect("task_templates.json is valid")
    })
}

/// Internal types: `(type, required properties, other accepted properties)`.
pub const INTERNAL: &[(&str, &[&str], &[&str])] = &[
    ("apt.upgrade.filename.leading.slash", &[], &[]),
    ("assetBlob.blobRef.migration", &[], &[]),
    ("assetBlob.cleanup", &[], &["contentStore", "format"]),
    ("audit.events.cleanup", &[], &[]),
    ("automatic.yum.metadata.rebuild", &["repositoryName"], &[]),
    ("azure.soft.deleted.blobstore.migration", &[], &[]),
    ("cleanup.orphaned.search.records", &[], &[]),
    ("component.normalize.version", &[], &[]),
    ("component.renormalize.version", &[], &[]),
    ("conan.version.install.task", &[], &[]),
    ("content.usage.aggregation", &[], &[]),
    ("create.component.index.task", &[], &[]),
    ("docker.fix.content.type", &[], &[]),
    ("external.blobstore.metadata", &["repositoryName"], &[]),
    ("firewall.audit", &[], &[]),
    ("firewall.ignore-patterns", &[], &[]),
    ("firewall.onboarding.synchronization", &[], &[]),
    ("firewall.proprietary.name.sync", &["repositoryName"], &[]),
    ("firewall.quarantine.timestamp.reset", &[], &[]),
    (
        "healthcheck",
        &[],
        &[
            "repositoryName",
            "nextDownloadTime",
            "nextUploadTime",
            "state",
        ],
    ),
    (
        "hosted.repository.evaluation.descope.pending.index",
        &[],
        &[],
    ),
    ("malicious-risk-on-disk-auto-enable-rhc", &[], &[]),
    (
        "malware.remediator",
        &["repositoryName"],
        &["enableMalwareCleanup"],
    ),
    ("nexus.apikey.secrets", &[], &[]),
    (
        "nexus.blobstore.metrics.migration.task",
        &["blobstoreName"],
        &[],
    ),
    (
        "nexus.huggingface.headers.reconcile",
        &["repositoryName"],
        &[],
    ),
    ("nexus.huggingface.xet.presigned_url.sweep", &[], &[]),
    ("nxrm2.privilege.upgrade", &[], &[]),
    ("old.reconcile.migration", &[], &[]),
    ("quartz.jobkey.unification", &[], &[]),
    ("reencrypt.principals", &[], &[]),
    (
        "reindex.search.records.filtered.by.pattern",
        &["filterCondition"],
        &[],
    ),
    (
        "repository.alpine.rebuild-metadata.automatic",
        &["repositoryName"],
        &[],
    ),
    (
        "repository.apt.rebuild-metadata.automatic",
        &["repositoryName"],
        &[],
    ),
    ("repository.asset.blob.index.migration", &[], &[]),
    ("repository.bearer.token.config.migration", &[], &[]),
    ("repository.blob.mismatch.task", &["repositoryName"], &[]),
    ("repository.cleanup", &[], &[]),
    ("repository.pypi.repair-metadata-content-type", &[], &[]),
    (
        "repository.ruby.automated.rebuild.versions",
        &["repositoryName"],
        &[],
    ),
    (
        "repository.ruby.mark.dirty.gem.info",
        &["repositoryName"],
        &[],
    ),
    (
        "repository.ruby.rebuild.attributes",
        &["repositoryName"],
        &[],
    ),
    (
        "repository.rubygems.generate-sha256-checksums",
        &["repositoryName"],
        &[],
    ),
    ("repository.search.update", &[], &[]),
    ("s3.compact.task.scheduling.migration", &[], &[]),
    ("script", &["language"], &["source"]),
    ("search.text.pattern.ops.index.migration", &[], &[]),
    ("secrets.migration", &[], &[]),
    ("security.secrets.re-encrypt", &[], &[]),
    ("tasklog.cleanup", &[], &[]),
    ("trusted.certificates.migration", &[], &[]),
];

/// What a type id is.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Offered(&'static Template),
    Internal {
        required: &'static [&'static str],
        optional: &'static [&'static str],
    },
    Unknown,
}

pub fn lookup(type_id: &str) -> Kind {
    if let Some(t) = templates().iter().find(|t| t.kind == type_id) {
        return Kind::Offered(t);
    }
    match INTERNAL.iter().find(|(t, _, _)| *t == type_id) {
        Some((_, required, optional)) => Kind::Internal { required, optional },
        None => Kind::Unknown,
    }
}

impl Kind {
    /// The template name (`typeName` of a task).
    pub fn type_name(&self) -> Option<&'static str> {
        match self {
            Kind::Offered(t) => Some(t.name.as_str()),
            _ => None,
        }
    }

    /// The properties that must hold a non-empty value, in form order.
    pub fn required(&self) -> Vec<&'static str> {
        match self {
            Kind::Offered(t) => t
                .form_fields
                .iter()
                .filter(|f| f.required)
                .map(|f| f.id.as_str())
                .collect(),
            Kind::Internal { required, .. } => required.to_vec(),
            Kind::Unknown => Vec::new(),
        }
    }

    /// Every property the type accepts, in form order.
    pub fn accepted(&self) -> Vec<&'static str> {
        match self {
            Kind::Offered(t) => t.form_fields.iter().map(|f| f.id.as_str()).collect(),
            Kind::Internal { required, optional } => {
                required.iter().chain(optional.iter()).copied().collect()
            }
            Kind::Unknown => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_43_offered_templates_load_with_unique_types() {
        let t = templates();
        assert_eq!(t.len(), 43);
        let mut types: Vec<_> = t.iter().map(|t| t.kind.as_str()).collect();
        types.sort_unstable();
        types.dedup();
        assert_eq!(types.len(), 43);
        for tpl in t {
            let keys: Vec<_> = tpl.properties.0.iter().map(|(k, _)| k.as_str()).collect();
            let ids: Vec<_> = tpl.form_fields.iter().map(|f| f.id.as_str()).collect();
            assert_eq!(keys, ids, "{}", tpl.kind);
            assert!(tpl.enabled);
            assert_eq!(tpl.alert_email.as_deref(), Some("admin@example.com"));
        }
    }

    #[test]
    fn compact_template_is_exact() {
        let Kind::Offered(t) = lookup("blobstore.compact") else {
            panic!("compact not offered")
        };
        let v = serde_json::to_value(t).unwrap();
        assert_eq!(v["name"], "Admin - Compact blob store");
        assert_eq!(
            v["properties"],
            serde_json::json!({"blobstoreName": "", "blobsOlderThan": ""})
        );
        assert_eq!(
            v["formFields"][0]["storeApi"],
            "coreui_Blobstore.readWithAll"
        );
        assert_eq!(v["formFields"][1]["minValue"], "0");
        assert_eq!(v["concurrentRun"], true);
        // key order is the Nexus one
        let s = serde_json::to_string(t).unwrap();
        assert!(s.starts_with("{\"type\":\"blobstore.compact\",\"name\":"));
    }

    #[test]
    fn kinds_and_property_rules() {
        assert!(matches!(
            lookup("repository.cleanup"),
            Kind::Internal { .. }
        ));
        assert!(matches!(lookup("repository.export"), Kind::Unknown));
        assert!(INTERNAL
            .iter()
            .all(|(t, _, _)| !matches!(lookup(t), Kind::Offered(_))));
        assert_eq!(INTERNAL.len(), 51);
        assert_eq!(
            lookup("repository.docker.gc").required(),
            ["repositoryName", "deployOffset"]
        );
        assert_eq!(lookup("script").required(), ["language"]);
        assert_eq!(lookup("script").accepted(), ["language", "source"]);
        assert_eq!(
            lookup("blobstore.compact").type_name(),
            Some("Admin - Compact blob store")
        );
        assert!(lookup("repository.cleanup").type_name().is_none());
    }
}
