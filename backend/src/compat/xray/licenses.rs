//! The licence catalogue and licence overrides (plan task 3.4; REQ-XRAY-DATA-028,
//! 105, 108, 115).
//!
//! - `GET /xray/api/v1/licensesNames` lists `Unknown` first, then the built-in
//!   catalogue ([`catalogue`], the ScanCode LicenseDB key set, CC-BY-4.0: see
//!   `THIRD_PARTY_NOTICES` and `data/gen-licenses.sh`), then the custom
//!   licences (`isCustom: true`). `priority` `0` is shown as an absent field.
//! - `POST /xray/api/v1/licensesNames/customLicense` adds a custom licence and
//!   `DELETE /xray/ui/licensesNames/<name>` removes it.
//! - `POST /xray/api/v1/licensesNames/priorities` sets a priority; there is no
//!   `GET` (`404 page not found`).
//! - The License Studio write routes of
//!   [`crate::compat::later::license_studio`] validate the body; a write that
//!   passes reaches [`resolve`] (installed by [`install`]), which stores a
//!   licence override (shown in the artifact summary, [`apply_overrides`]) or
//!   the copyrights (stored, never shown) for a component version a scan has
//!   seen, and answers `404` with the route's error for any other.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, OnceLock};

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::later::edge::router_404;
use crate::compat::later::license_studio::{self, Write};
use crate::compat::scan::findings::{self, UNKNOWN_LICENSE};
use crate::compat::scan::view::ComponentView;
use crate::compat::xray::summary::internal;
use crate::compat::xray::wire::{info, parse_object, BodyError, XrayAdmin};

/// The gzipped catalogue asset (`data/gen-licenses.sh`).
const CATALOGUE_GZ: &[u8] = include_bytes!("data/licenses.json.gz");

/// The priority most licences have.
pub const DEFAULT_PRIORITY: i64 = -1;
/// The priority of `Unknown`.
pub const UNKNOWN_PRIORITY: i64 = 2_147_483_647;

/// One catalogue licence.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Licence {
    pub name: String,
    #[serde(default)]
    pub full_name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub references: Vec<String>,
}

/// The built-in catalogue, sorted by name, without `Unknown`.
pub fn catalogue() -> &'static [Licence] {
    static CAT: OnceLock<Vec<Licence>> = OnceLock::new();
    CAT.get_or_init(|| {
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(CATALOGUE_GZ)
            .read_to_end(&mut raw)
            .expect("licence catalogue asset is gzip");
        let mut all: Vec<Licence> =
            serde_json::from_slice(&raw).expect("licence catalogue asset is JSON");
        all.retain(|l| !l.name.eq_ignore_ascii_case(UNKNOWN_LICENSE));
        all
    })
}

fn by_lower() -> &'static HashMap<String, usize> {
    static IDX: OnceLock<HashMap<String, usize>> = OnceLock::new();
    IDX.get_or_init(|| {
        catalogue()
            .iter()
            .enumerate()
            .map(|(i, l)| (l.name.to_ascii_lowercase(), i))
            .collect()
    })
}

/// The catalogue licence named `name` (case-insensitive).
pub fn find(name: &str) -> Option<&'static Licence> {
    by_lower()
        .get(&name.trim().to_ascii_lowercase())
        .map(|i| &catalogue()[*i])
}

/// A custom licence row.
#[derive(Debug, Clone, PartialEq, arsenal_store::FromRow)]
pub struct Custom {
    pub name: String,
    pub full_name: String,
    pub refs: Value,
    pub category: String,
}

/// One `licensesNames` entry. `priority` `0` is left out.
pub fn entry_doc(
    name: &str,
    full_name: &str,
    category: &str,
    references: &[String],
    priority: i64,
    default_priority: i64,
    custom: bool,
) -> Value {
    let mut m = Map::new();
    m.insert("name".into(), json!(name));
    if !full_name.is_empty() {
        m.insert("full_name".into(), json!(full_name));
    }
    if !references.is_empty() {
        m.insert("references".into(), json!(references));
    }
    m.insert("category".into(), json!(category));
    if priority != 0 {
        m.insert("priority".into(), json!(priority));
    }
    m.insert("default_priority".into(), json!(default_priority));
    if custom {
        m.insert("isCustom".into(), json!(true));
    }
    Value::Object(m)
}

fn refs_of(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The whole `licensesNames` answer: `Unknown`, the catalogue, the custom
/// licences; `priorities` maps a licence name to its set priority.
pub fn names_doc(customs: &[Custom], priorities: &HashMap<String, i64>) -> Vec<Value> {
    let pr = |name: &str, default: i64| priorities.get(name).copied().unwrap_or(default);
    let mut out = Vec::with_capacity(catalogue().len() + customs.len() + 1);
    out.push(entry_doc(
        UNKNOWN_LICENSE,
        "Unknown license",
        "Unknown",
        &[],
        pr(UNKNOWN_LICENSE, UNKNOWN_PRIORITY),
        UNKNOWN_PRIORITY,
        false,
    ));
    for l in catalogue() {
        out.push(entry_doc(
            &l.name,
            &l.full_name,
            &l.category,
            &l.references,
            pr(&l.name, DEFAULT_PRIORITY),
            DEFAULT_PRIORITY,
            false,
        ));
    }
    for c in customs {
        out.push(entry_doc(
            &c.name,
            &c.full_name,
            &c.category,
            &refs_of(&c.refs),
            pr(&c.name, DEFAULT_PRIORITY),
            DEFAULT_PRIORITY,
            true,
        ));
    }
    out
}

/// The canonical name of a built-in licence (`Unknown` or the catalogue).
pub fn builtin_name(key: &str) -> Option<String> {
    if key.trim().eq_ignore_ascii_case(UNKNOWN_LICENSE) {
        return Some(UNKNOWN_LICENSE.to_owned());
    }
    find(key).map(|l| l.name.clone())
}

/// The full name of a catalogue licence, if any.
pub fn full_name(key: &str) -> Option<&'static str> {
    find(key)
        .map(|l| l.full_name.as_str())
        .filter(|n| !n.is_empty())
}

pub const PRIORITY_SET: &str = "License priority have been set successfully to the license key";

/// The priority answer text.
pub fn priority_info(key: &str, priority: i64) -> String {
    format!("{PRIORITY_SET} '{key}'. New priority:{priority}.")
}

/// The unknown-key text of `licensesNames/priorities`.
pub fn priority_unknown(key: &str) -> String {
    format!("Failed to set priority to the license. Error: Failed to find license for key {key}")
}

/// `(key, priority)` of a priorities body; an omitted priority is `0`.
pub fn parse_priority(body: &[u8]) -> Result<(String, i64), XrayError> {
    let m = parse_object(body, BodyError::Json)?;
    let key = match m.get("key") {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        _ => return Err(BodyError::Json.to_error()),
    };
    let priority = match m.get("priority") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_i64()
            .filter(|p| i32::try_from(*p).is_ok())
            .ok_or_else(|| BodyError::Json.to_error())?,
    };
    Ok((key, priority))
}

/// A custom licence body, checked: a name is required.
pub fn parse_custom(body: &[u8]) -> Result<Custom, XrayError> {
    let m = parse_object(body, BodyError::Json)?;
    let s = |k: &str| -> Result<String, XrayError> {
        match m.get(k) {
            None | Some(Value::Null) => Ok(String::new()),
            Some(Value::String(v)) => Ok(v.trim().to_owned()),
            _ => Err(BodyError::Json.to_error()),
        }
    };
    let refs = match m.get("references") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) if a.iter().all(Value::is_string) => {
            refs_of(&Value::Array(a.clone()))
        }
        _ => return Err(BodyError::Json.to_error()),
    };
    let name = s("name")?;
    if name.is_empty() {
        return Err(XrayError::new(
            StatusCode::BAD_REQUEST,
            "Failed to add custom license. Error: license name is required",
        ));
    }
    let category = s("category")?;
    Ok(Custom {
        name,
        full_name: s("full_name")?,
        refs: json!(refs),
        category: if category.is_empty() {
            "Uncategorized".into()
        } else {
            category
        },
    })
}

/// The licences of each component after its overrides: an override replaces
/// `Unknown` and is added to the other licences once.
pub fn apply_overrides(components: &mut [ComponentView], overrides: &[(String, String)]) {
    for c in components.iter_mut() {
        let mine: Vec<&String> = overrides
            .iter()
            .filter(|(cid, _)| *cid == c.component_id)
            .map(|(_, l)| l)
            .collect();
        if mine.is_empty() {
            continue;
        }
        c.licenses.retain(|l| l != UNKNOWN_LICENSE);
        for l in mine {
            if !c.licenses.contains(l) {
                c.licenses.push(l.clone());
            }
        }
    }
}

/// The overrides stored for `component_ids`.
pub async fn overrides(
    db: &StorePool,
    component_ids: &[String],
) -> arsenal_store::Result<Vec<(String, String)>> {
    if component_ids.is_empty() {
        return Ok(Vec::new());
    }
    arsenal_store::query_as(
        "SELECT component_id, license FROM compat_xr_license_overrides \
         WHERE component_id = ANY($1) ORDER BY created_at, license",
    )
    .bind(component_ids)
    .fetch_all(db)
    .await
}

// ---------------------------------------------------------------------------
// License Studio writes
// ---------------------------------------------------------------------------

/// The component id of an assign-body component (`npm://name` + `1.0.0` →
/// `npm://name:1.0.0`).
pub fn component_of(c: &Value) -> Option<String> {
    let pid = c.get("package_id")?.as_str()?;
    let v = c.get("version")?.as_str()?;
    Some(format!("{pid}:{v}"))
}

/// The licence name to store: the catalogue's spelling when it has one.
pub fn stored_name(name: &str) -> String {
    builtin_name(name).unwrap_or_else(|| name.trim().to_owned())
}

/// Whether a scan has seen every component of `ids`. On a miss, artifacts
/// whose scan finished moments ago but whose findings the worker has not
/// derived yet are derived first, then the check is repeated.
async fn known(state: &SharedState, ids: &[String]) -> arsenal_store::Result<bool> {
    if seen(&state.db, ids).await? {
        return Ok(true);
    }
    let pending: Vec<uuid::Uuid> = arsenal_store::query_scalar(
        "SELECT DISTINCT r.artifact_id FROM scan_results r \
         LEFT JOIN compat_xr_artifacts x ON x.artifact_id = r.artifact_id \
         WHERE r.completed_at > now() - interval '15 minutes' \
           AND (x.findings_at IS NULL OR x.findings_at < r.completed_at) \
         LIMIT 20",
    )
    .fetch_all(&state.db)
    .await?;
    if pending.is_empty() {
        return Ok(false);
    }
    for id in pending {
        if let Err(e) = findings::ensure(&state.db, Some(&state.storage_registry), id).await {
            tracing::warn!(artifact = %id, error = %e, "compat xray findings not derived");
        }
    }
    seen(&state.db, ids).await
}

async fn seen(db: &StorePool, ids: &[String]) -> arsenal_store::Result<bool> {
    let n: i64 = arsenal_store::query_scalar(
        "SELECT count(DISTINCT component_id) FROM compat_xr_components WHERE component_id = ANY($1)",
    )
    .bind(ids)
    .fetch_one(db)
    .await?;
    Ok(n as usize == ids.len())
}

async fn add_overrides(db: &StorePool, ids: &[String], license: &str) -> arsenal_store::Result<()> {
    arsenal_store::query(
        "INSERT INTO compat_xr_license_overrides (component_id, license) \
         SELECT unnest($1::text[]), $2 ON CONFLICT DO NOTHING",
    )
    .bind(ids)
    .bind(license)
    .execute(db)
    .await?;
    Ok(())
}

/// What a validated write stores and answers.
pub async fn resolve(state: &SharedState, route: Write, raw: &[u8]) -> Result<Response, XrayError> {
    let db = &state.db;
    let body: Value = serde_json::from_slice(raw).map_err(|_| BodyError::Json.to_error())?;
    let unknown = || XrayError::new(StatusCode::NOT_FOUND, route.failure());
    let license = || {
        body.get("license")
            .and_then(|l| l.get("name"))
            .and_then(Value::as_str)
            .map(stored_name)
            .unwrap_or_default()
    };
    match route {
        Write::Assign => {
            let comp = body.get("component").unwrap_or(&Value::Null);
            let cid = component_of(comp).ok_or_else(unknown)?;
            if !known(state, std::slice::from_ref(&cid))
                .await
                .map_err(internal)?
            {
                return Err(unknown());
            }
            let lic = license();
            add_overrides(db, std::slice::from_ref(&cid), &lic)
                .await
                .map_err(internal)?;
            let pid = comp.get("package_id").and_then(Value::as_str).unwrap_or("");
            Ok(info(
                StatusCode::OK,
                format!("license '{lic}' has been successfully added to component '{pid}'"),
            ))
        }
        Write::AssignBulk => {
            let ids: Vec<String> = body
                .get("components")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(component_of).collect())
                .unwrap_or_default();
            let mut uniq = ids.clone();
            uniq.sort();
            uniq.dedup();
            if uniq.is_empty() || !known(state, &uniq).await.map_err(internal)? {
                return Err(unknown());
            }
            let lic = license();
            add_overrides(db, &uniq, &lic).await.map_err(internal)?;
            Ok(info(
                StatusCode::OK,
                format!("license '{lic}' has been successfully added to multiple components"),
            ))
        }
        Write::Copyrights => {
            let cid = body
                .get("component_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if !known(state, std::slice::from_ref(&cid))
                .await
                .map_err(internal)?
            {
                return Err(unknown());
            }
            arsenal_store::query(
                "INSERT INTO compat_xr_copyrights (component_id, copyrights) VALUES ($1, $2) \
                 ON CONFLICT (component_id) DO UPDATE SET copyrights = EXCLUDED.copyrights, \
                 updated_at = now()",
            )
            .bind(&cid)
            .bind(body.get("copyrights").cloned().unwrap_or(json!([])))
            .execute(db)
            .await
            .map_err(internal)?;
            Ok(info(
                StatusCode::OK,
                format!("Copyrights have been successfully assigned to component '{cid}'"),
            ))
        }
    }
}

/// Installs [`resolve`] behind the License Studio write routes.
pub fn install(state: &SharedState) {
    let state = state.clone();
    license_studio::set_resolver(Arc::new(move |route, body: Bytes| {
        let state = state.clone();
        Box::pin(async move {
            match resolve(&state, route, &body).await {
                Ok(r) => r,
                Err(e) => e.into_response(),
            }
        })
    }));
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

pub fn routes() -> Router<SharedState> {
    let r404 = || async { router_404() };
    Router::new()
        .route(
            "/xray/api/v1/licensesNames",
            axum::routing::get(list).fallback(r404),
        )
        .route(
            "/xray/api/v1/licensesNames/customLicense",
            post(add_custom).fallback(r404),
        )
        .route(
            "/xray/api/v1/licensesNames/priorities",
            post(set_priority).fallback(r404),
        )
        .route(
            "/xray/ui/licensesNames/{name}",
            delete(delete_custom).fallback(r404),
        )
}

async fn customs(db: &StorePool) -> arsenal_store::Result<Vec<Custom>> {
    arsenal_store::query_as(
        "SELECT name, full_name, refs, category FROM compat_xr_licenses_custom ORDER BY created_at, name",
    )
    .fetch_all(db)
    .await
}

async fn priorities(db: &StorePool) -> arsenal_store::Result<HashMap<String, i64>> {
    let rows: Vec<(String, i32)> =
        arsenal_store::query_as("SELECT name, priority FROM compat_xr_license_priorities")
            .fetch_all(db)
            .await?;
    Ok(rows.into_iter().map(|(n, p)| (n, i64::from(p))).collect())
}

async fn list(_: CompatUser, State(state): State<SharedState>) -> Result<Response, XrayError> {
    let c = customs(&state.db).await.map_err(internal)?;
    let p = priorities(&state.db).await.map_err(internal)?;
    Ok(Json(names_doc(&c, &p)).into_response())
}

async fn custom_named(db: &StorePool, name: &str) -> arsenal_store::Result<Option<String>> {
    arsenal_store::query_scalar(
        "SELECT name FROM compat_xr_licenses_custom WHERE lower(name) = lower($1)",
    )
    .bind(name.trim())
    .fetch_optional(db)
    .await
}

async fn add_custom(
    _: XrayAdmin,
    State(state): State<SharedState>,
    body: Bytes,
) -> Result<Response, XrayError> {
    let c = parse_custom(&body)?;
    if builtin_name(&c.name).is_some()
        || custom_named(&state.db, &c.name)
            .await
            .map_err(internal)?
            .is_some()
    {
        return Err(XrayError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "Failed to add custom license. Error: license '{}' already exists",
                c.name
            ),
        ));
    }
    arsenal_store::query(
        "INSERT INTO compat_xr_licenses_custom (name, full_name, refs, category) VALUES ($1,$2,$3,$4)",
    )
    .bind(&c.name)
    .bind(&c.full_name)
    .bind(&c.refs)
    .bind(&c.category)
    .execute(&state.db)
    .await
    .map_err(internal)?;
    Ok(Json(json!({
        "name": c.name,
        "full_name": c.full_name,
        "references": c.refs,
        "category": c.category,
        "isCustom": true,
    }))
    .into_response())
}

async fn delete_custom(
    _: XrayAdmin,
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> Result<Response, XrayError> {
    let Some(stored) = custom_named(&state.db, &name).await.map_err(internal)? else {
        return Err(XrayError::new(
            StatusCode::NOT_FOUND,
            format!("Failed to delete custom license. Error: custom license '{name}' not found"),
        ));
    };
    let mut tx = state.db.begin().await.map_err(internal)?;
    for sql in [
        "DELETE FROM compat_xr_licenses_custom WHERE name = $1",
        "DELETE FROM compat_xr_license_priorities WHERE name = $1",
    ] {
        arsenal_store::query(sql)
            .bind(&stored)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(info(
        StatusCode::OK,
        format!("The custom license '{stored}' has been successfully deleted."),
    ))
}

async fn set_priority(
    _: XrayAdmin,
    State(state): State<SharedState>,
    body: Bytes,
) -> Result<Response, XrayError> {
    let (key, priority) = parse_priority(&body)?;
    let name = match builtin_name(&key) {
        Some(n) => Some(n),
        None if key.trim().is_empty() => None,
        None => custom_named(&state.db, &key).await.map_err(internal)?,
    };
    let Some(name) = name else {
        return Err(XrayError::new(
            StatusCode::BAD_REQUEST,
            priority_unknown(&key),
        ));
    };
    arsenal_store::query(
        "INSERT INTO compat_xr_license_priorities (name, priority) VALUES ($1, $2) \
         ON CONFLICT (name) DO UPDATE SET priority = EXCLUDED.priority, updated_at = now()",
    )
    .bind(&name)
    .bind(priority as i32)
    .execute(&state.db)
    .await
    .map_err(internal)?;
    Ok(info(StatusCode::OK, priority_info(&key, priority)))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn comp(id: &str, lic: &[&str]) -> ComponentView {
        ComponentView {
            component_id: id.into(),
            short_id: id.into(),
            pkg_type: "npm".into(),
            licenses: lic.iter().map(|s| s.to_string()).collect(),
            is_root: true,
            path: None,
        }
    }

    #[test]
    fn catalogue_is_large_sorted_and_knows_mit() {
        let c = catalogue();
        assert!(c.len() > 2000, "{}", c.len());
        let mit = find("mit").unwrap();
        assert_eq!(mit.name, "MIT");
        assert_eq!(mit.category, "Permissive");
        assert!(!mit.full_name.is_empty() && !mit.references.is_empty());
        assert!(find("0BSD").is_some() && find("Apache-2.0").is_some());
        assert!(find("unknown").is_none());
        assert_eq!(builtin_name("unknown").as_deref(), Some("Unknown"));
        assert_eq!(full_name("MIT"), Some("MIT License"));
        assert_eq!(full_name("no-such-zz"), None);
    }

    #[test]
    fn names_doc_puts_unknown_first_and_hides_priority_zero() {
        let customs = vec![Custom {
            name: "EP-x".into(),
            full_name: "x".into(),
            refs: json!(["https://e.invalid"]),
            category: "Uncategorized".into(),
        }];
        let mut p = HashMap::new();
        p.insert("0BSD".to_string(), 0);
        p.insert("MIT".to_string(), 7);
        let doc = names_doc(&customs, &p);
        assert_eq!(doc.len(), catalogue().len() + 2);
        assert_eq!(doc[0]["name"], "Unknown");
        assert_eq!(doc[0]["priority"], UNKNOWN_PRIORITY);
        let get = |n: &str| doc.iter().find(|e| e["name"] == n).unwrap().clone();
        assert!(get("0BSD").get("priority").is_none());
        assert_eq!(get("0BSD")["default_priority"], -1);
        assert_eq!(get("MIT")["priority"], 7);
        assert_eq!(get("Apache-2.0")["priority"], -1);
        let last = doc.last().unwrap();
        assert_eq!(last["isCustom"], true);
        assert_eq!(last["references"], json!(["https://e.invalid"]));
        assert!(get("MIT").get("isCustom").is_none());
    }

    #[test]
    fn priority_bodies_and_texts() {
        assert_eq!(
            parse_priority(br#"{"key":"0BSD","priority":7}"#).unwrap(),
            ("0BSD".into(), 7)
        );
        assert_eq!(
            parse_priority(br#"{"key":"0BSD"}"#).unwrap(),
            ("0BSD".into(), 0)
        );
        assert_eq!(
            parse_priority(br#"{"key":"0BSD","priority":"x"}"#)
                .unwrap_err()
                .status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert!(parse_priority(b"[]").is_err());
        assert_eq!(parse_priority(b"{}").unwrap(), (String::new(), 0));
        assert_eq!(
            priority_info("0BSD", 0),
            "License priority have been set successfully to the license key '0BSD'. New priority:0."
        );
        assert_eq!(
            priority_unknown("zz"),
            "Failed to set priority to the license. Error: Failed to find license for key zz"
        );
    }

    #[test]
    fn custom_bodies_need_a_name() {
        let c = parse_custom(
            br#"{"name":" EP-1 ","full_name":"f","references":["r"],"category":"Uncategorized"}"#,
        )
        .unwrap();
        assert_eq!((c.name.as_str(), c.refs.clone()), ("EP-1", json!(["r"])));
        assert_eq!(
            parse_custom(br#"{"name":"a"}"#).unwrap().category,
            "Uncategorized"
        );
        assert_eq!(
            parse_custom(br#"{"full_name":"f"}"#).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            parse_custom(br#"{"name":"a","references":"r"}"#)
                .unwrap_err()
                .status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert!(parse_custom(b"nope").is_err());
    }

    #[test]
    fn overrides_replace_unknown_and_add_once() {
        let mut cs = vec![comp("npm://a:1", &["Unknown"]), comp("npm://b:1", &["ISC"])];
        apply_overrides(
            &mut cs,
            &[
                ("npm://a:1".into(), "MIT".into()),
                ("npm://a:1".into(), "Apache-2.0".into()),
                ("npm://b:1".into(), "ISC".into()),
            ],
        );
        assert_eq!(cs[0].licenses, vec!["MIT", "Apache-2.0"]);
        assert_eq!(cs[1].licenses, vec!["ISC"]);
        let mut none = vec![comp("npm://c:1", &["Unknown"])];
        apply_overrides(&mut none, &[]);
        assert_eq!(none[0].licenses, vec!["Unknown"]);
    }

    #[test]
    fn assign_component_ids_and_names() {
        assert_eq!(
            component_of(&json!({"package_id":"npm://x","version":"1.0.0"})).as_deref(),
            Some("npm://x:1.0.0")
        );
        assert_eq!(component_of(&json!({"package_id":"npm://x"})), None);
        assert_eq!(stored_name("mit"), "MIT");
        assert_eq!(stored_name(" EP-custom "), "EP-custom");
    }
}
