//! A registry freeze fences persisted content as well as HTTP requests.
//! The setting and data live on the same revision chain. An older in-flight
//! writer therefore cannot commit past a successful freeze on another node.
use crate::{Cell, Error, Result, engine::Snapshot};

pub const READ_ONLY_SETTING: &str = "registry_read_only";

impl Snapshot {
    pub(crate) fn registry_read_only(&self) -> Result<bool> {
        // system_settings begins with the key and its JSON value (schema.sql).
        for row in self.rows("system_settings")?.values() {
            if matches!(row.first(), Some(Cell::Text(key)) if key == READ_ONLY_SETTING) {
                return match row.get(1) {
                    Some(Cell::Text(v)) if v == "true" => Ok(true),
                    Some(Cell::Text(v)) if v == "false" => Ok(false),
                    _ => Err(Error::invalid("registry read-only setting")),
                };
            }
        }
        Ok(false)
    }

    pub(crate) fn check_registry_mode(&self) -> Result<()> {
        // Keep auth/session, audit, health, statistics and control-plane
        // bookkeeping live. Content changes from workers or internal routes
        // are blocked even when no HTTP request initiated them.
        if self.dirty.iter().any(|(table, _)| {
            matches!(
                table.as_str(),
                "repositories"
                    | "repository_config"
                    | "repository_versions"
                    | "repository_version_packages"
                    | "repository_labels"
                    | "artifacts"
                    | "artifact_versions"
                    | "artifact_labels"
                    | "artifact_metadata"
                    | "packages"
                    | "package_versions"
                    | "upload_sessions"
                    | "upload_chunks"
                    | "oci_tags"
                    | "oci_manifests"
                    | "oci_blobs"
                    | "oci_image_blobs"
                    | "oci_image_manifests"
                    | "oci_manifest_refs"
                    | "oci_manifest_subjects"
                    | "oci_upload_sessions"
                    | "oci_upload_parts"
            )
        }) && self.registry_read_only()?
        {
            return Err(Error::fault("25006", "registry is read-only"));
        }
        Ok(())
    }
}
