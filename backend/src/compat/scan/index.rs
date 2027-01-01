//! The indexed-repository set (plan task 2.1; REQ-SCAN-010, 011;
//! REQ-XRAY-DATA-095).
//!
//! A repository is indexed when its compat config carries `xrayIndex: true`
//! (stored by the repository API, [`crate::compat::repos`]). This module
//! keeps the native scanner in step with that flag: an indexed local
//! repository scans on upload, an indexed remote scans what it caches. A
//! virtual repository is never indexed itself (hook H4, [`normalize`]).
//!
//! Hooks: H3 ([`on_repo_saved`]) and H4 ([`normalize`]) in
//! `compat/repos/handlers.rs`. [`set_indexed`] is the writer behind
//! `PUT /xray/api/v1/binMgr/default/repos`.

use std::collections::HashSet;

use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::repos::model::{PackageType, RClass, RepoView};
use crate::error::{AppError, Result};
use crate::services::scan_config_service::{ScanConfigService, UpsertScanConfigRequest};

/// The repository config key that marks a repository as indexed.
pub const FIELD: &str = "xrayIndex";

/// The native proxy scan action an indexed remote uses: findings are
/// recorded, a pull is never refused by the native gate. Blocking is Xray's
/// (watch + policy, plan phase 4), not the native threshold's.
const PROXY_ACTION: &str = "record_only";

/// Whether a stored config marks its repository indexed.
pub fn is_indexed(config: &Map<String, Value>) -> bool {
    config.get(FIELD).and_then(Value::as_bool).unwrap_or(false)
}

/// H4: a virtual repository is not indexed itself, so a create or update
/// body loses its `xrayIndex` (it reads back absent, REQ-XRAY-DATA-095).
pub fn normalize(rclass: RClass, body: &mut Map<String, Value>) {
    if rclass == RClass::Virtual {
        body.remove(FIELD);
    }
}

/// The `type` of an index-list entry: `local` or `remote` (a federated
/// repository is a local one here).
fn entry_type(rclass: RClass) -> &'static str {
    match rclass {
        RClass::Remote => "remote",
        RClass::Virtual => "virtual",
        RClass::Local | RClass::Federated => "local",
    }
}

/// The `pkg_type` of an index-list entry, in the original's spelling:
/// `npm` lower case, the others as the repository list shows them
/// (`Docker`, `Maven`, ...). Clients compare it case-insensitively.
pub fn xray_pkg_type(pkg: &PackageType) -> &'static str {
    match pkg.name {
        "npm" => "npm",
        "oci" => "OCI",
        _ => pkg.display,
    }
}

/// The index document of `GET /xray/api/v1/binMgr/<id>/repos`: every
/// non-virtual repository, under `indexed_repos` or `non_indexed_repos`.
pub fn index_doc(views: &[RepoView]) -> Value {
    let mut indexed = Vec::new();
    let mut other = Vec::new();
    for v in views.iter().filter(|v| v.rclass != RClass::Virtual) {
        let entry = json!({
            "name": v.key,
            "type": entry_type(v.rclass),
            "pkg_type": xray_pkg_type(&v.package_type),
        });
        if is_indexed(&v.config) {
            indexed.push(entry);
        } else {
            other.push(entry);
        }
    }
    json!({ "indexed_repos": indexed, "non_indexed_repos": other })
}

/// The repository names of a `PUT .../repos` body. `None` when the body
/// has no `indexed_repos` array (`400`). Entries without a string `name`
/// are skipped.
pub fn requested_set(body: &Map<String, Value>) -> Option<HashSet<String>> {
    let list = body.get("indexed_repos")?.as_array()?;
    Some(
        list.iter()
            .filter_map(|e| e.get("name").and_then(Value::as_str))
            .map(str::to_string)
            .collect(),
    )
}

/// The flips a `PUT .../repos` implies: each non-virtual repository whose
/// indexed state differs from its membership in `wanted`, with the new
/// state. The set is replaced, not extended (REQ-SCAN-011).
pub fn changes<'a>(views: &'a [RepoView], wanted: &HashSet<String>) -> Vec<(&'a RepoView, bool)> {
    views
        .iter()
        .filter(|v| v.rclass != RClass::Virtual)
        .filter_map(|v| {
            let on = wanted.contains(&v.key);
            (is_indexed(&v.config) != on).then_some((v, on))
        })
        .collect()
}

/// The native scan-config patch for an indexed (`on`) or unindexed
/// repository of `rclass`. A repository that already has a native scan
/// config (`configured`) keeps its proxy scan action: indexing never
/// downgrades a gate set up natively.
pub fn native_patch(rclass: RClass, on: bool, configured: bool) -> UpsertScanConfigRequest {
    let remote = rclass == RClass::Remote;
    UpsertScanConfigRequest {
        scan_enabled: Some(on),
        scan_on_upload: Some(on),
        scan_on_proxy: remote.then_some(on),
        proxy_scan_action: (remote && on && !configured).then(|| PROXY_ACTION.to_string()),
        ..Default::default()
    }
}

/// Turns the native scanner on or off for `repo_id`.
async fn sync_native(state: &SharedState, repo_id: Uuid, rclass: RClass, on: bool) -> Result<()> {
    let service = ScanConfigService::new(state.db.clone());
    let configured = service.get_config(repo_id).await?.is_some();
    service
        .upsert_config(repo_id, &native_patch(rclass, on, configured))
        .await?;
    Ok(())
}

/// H3: after the repository API stored `config`, the native scanner
/// follows a changed `xrayIndex` (`before` is `None` on create).
pub async fn on_repo_saved(
    state: &SharedState,
    repo_id: Uuid,
    rclass: RClass,
    before: Option<&Map<String, Value>>,
    config: &Map<String, Value>,
) -> Result<()> {
    let was = before.is_some_and(is_indexed);
    let now = rclass != RClass::Virtual && is_indexed(config);
    if was == now {
        return Ok(());
    }
    sync_native(state, repo_id, rclass, now).await
}

/// Sets the indexed state of one repository: its stored `xrayIndex` and
/// the native scanner. A repository without a compat row gets one only to
/// turn indexing on (off is already its default).
pub async fn set_indexed(state: &SharedState, view: &RepoView, on: bool) -> Result<()> {
    let db_err = |e: arsenal_store::Error| AppError::Database(e.to_string());
    let repo_id: Uuid = arsenal_store::query_scalar("SELECT id FROM repositories WHERE key = $1")
        .bind(&view.key)
        .fetch_one(&state.db)
        .await
        .map_err(db_err)?;
    let updated = arsenal_store::query(
        "UPDATE compat_repo_config \
            SET config = jsonb_set(config, '{xrayIndex}', to_jsonb($2::boolean)), \
                updated_at = now() \
          WHERE repository_id = $1",
    )
    .bind(repo_id)
    .bind(on)
    .execute(&state.db)
    .await
    .map_err(db_err)?
    .rows_affected();
    if updated == 0 && on {
        let mut config = Map::new();
        config.insert(FIELD.into(), Value::Bool(true));
        crate::compat::repos::store::save(
            &state.db,
            repo_id,
            view.rclass,
            &view.package_type,
            &config,
        )
        .await?;
    }
    sync_native(state, repo_id, view.rclass, on).await
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str) -> PackageType {
        PackageType::parse(name).unwrap()
    }

    fn view(key: &str, rclass: RClass, p: &str, indexed: Option<bool>) -> RepoView {
        let mut config = Map::new();
        if let Some(i) = indexed {
            config.insert(FIELD.into(), Value::Bool(i));
        }
        RepoView {
            key: key.into(),
            rclass,
            package_type: pkg(p),
            description: None,
            url: None,
            username: None,
            has_password: false,
            members: vec![],
            config,
        }
    }

    #[test]
    fn virtual_bodies_lose_the_flag() {
        let mut body = json!({"xrayIndex": true, "rclass": "virtual"})
            .as_object()
            .cloned()
            .unwrap();
        normalize(RClass::Local, &mut body);
        assert!(is_indexed(&body));
        normalize(RClass::Virtual, &mut body);
        assert!(!body.contains_key(FIELD));
        assert!(!is_indexed(&body));
    }

    #[test]
    fn the_index_doc_splits_and_skips_virtuals() {
        let views = vec![
            view("a", RClass::Local, "npm", Some(true)),
            view("b", RClass::Remote, "docker", Some(true)),
            view("c", RClass::Local, "maven", Some(false)),
            view("d", RClass::Local, "generic", None),
            view("v", RClass::Virtual, "npm", Some(true)),
            view("f", RClass::Federated, "oci", None),
        ];
        let doc = index_doc(&views);
        assert_eq!(
            doc["indexed_repos"],
            json!([
                {"name": "a", "type": "local", "pkg_type": "npm"},
                {"name": "b", "type": "remote", "pkg_type": "Docker"},
            ])
        );
        let other: Vec<&str> = doc["non_indexed_repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(other, ["c", "d", "f"]);
        assert_eq!(doc["non_indexed_repos"][2]["type"], "local");
        assert_eq!(doc["non_indexed_repos"][2]["pkg_type"], "OCI");
        assert_eq!(doc["non_indexed_repos"][0]["pkg_type"], "Maven");
    }

    #[test]
    fn a_put_body_needs_indexed_repos() {
        let o = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(requested_set(&o(json!({}))), None);
        assert_eq!(requested_set(&o(json!({"indexed_repos": "x"}))), None);
        let set = requested_set(&o(json!({"indexed_repos": [
            {"name": "a", "type": "local"}, {"type": "local"}, {"name": 3}
        ]})))
        .unwrap();
        assert_eq!(set, HashSet::from(["a".to_string()]));
        assert!(requested_set(&o(json!({"indexed_repos": []})))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_put_replaces_the_set() {
        let views = vec![
            view("a", RClass::Local, "npm", Some(true)),
            view("b", RClass::Local, "npm", None),
            view("c", RClass::Remote, "npm", Some(true)),
            view("v", RClass::Virtual, "npm", None),
        ];
        let wanted = HashSet::from(["b".to_string(), "c".to_string(), "v".to_string()]);
        let flips: Vec<(&str, bool)> = changes(&views, &wanted)
            .into_iter()
            .map(|(v, on)| (v.key.as_str(), on))
            .collect();
        assert_eq!(flips, [("a", false), ("b", true)]);
    }

    #[test]
    fn the_native_patch_follows_the_class() {
        let l = native_patch(RClass::Local, true, false);
        assert_eq!(
            (l.scan_enabled, l.scan_on_upload, l.scan_on_proxy),
            (Some(true), Some(true), None)
        );
        assert_eq!(l.proxy_scan_action, None);
        let r = native_patch(RClass::Remote, true, false);
        assert_eq!(r.scan_on_proxy, Some(true));
        assert_eq!(r.proxy_scan_action.as_deref(), Some(PROXY_ACTION));
        let off = native_patch(RClass::Remote, false, false);
        assert_eq!(
            (off.scan_enabled, off.scan_on_upload, off.scan_on_proxy),
            (Some(false), Some(false), Some(false))
        );
        assert_eq!(off.proxy_scan_action, None);
        assert_eq!(
            native_patch(RClass::Local, false, false).scan_enabled,
            Some(false)
        );
        // A remote with a native scan config keeps its proxy action.
        assert_eq!(
            native_patch(RClass::Remote, true, true).proxy_scan_action,
            None
        );
    }
}
