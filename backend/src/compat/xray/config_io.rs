//! Event domains and configuration export/import (plan task 9.4;
//! REQ-XRAY-DATA-008, 106).
//!
//! - `GET /xray/api/v1/internal/events/domains` (admin) lists the event
//!   domains platform webhooks can subscribe to: `xray_scan_status` with the
//!   types `done`, `failed`, `partial` and `not_supported`, each with a
//!   `payload_sample` (JSON text) whose `overall.status` is the type in upper
//!   case ([`domains`]).
//! - `POST /xray/api/v1/configuration/export` (admin) answers the original's
//!   `Successfully exported config to file <id>_xray_exported_config_<ts>.zip
//!   under {XRAY_HOME}/var/work/server/backup/config/` for any flag set,
//!   including all false (as the original does). We keep no Xray home and
//!   write no file: the answer is the wire text only.
//! - `POST /xray/api/v1/configuration/import` and `/xray/api/v2/import/
//!   configuration` (admin) validate `src_path` with the original texts
//!   ([`check_src_path`]). There is no backup directory here, so every path
//!   that passes the check names a file that does not exist: v1 answers `500
//!   Failed to import config`, v2 `500 Failed to get watches`. An import
//!   would replace the policies and watches of all users; it is not served.

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::error::XrayError;
use crate::compat::later::edge::router_404;
use crate::compat::xray::system::XRAY_ID;
use crate::compat::xray::wire::{info, require_json_type, XrayAdmin};

pub const EXPORT_DIR: &str = "{XRAY_HOME}/var/work/server/backup/config/";
pub const SRC_BLANK: &str = "Request payload is invalid as src_path path shouldn't be blank";
pub const SRC_NOT_RELATIVE: &str = "Request payload is invalid as Invalid value for src_path, \
     src_path should be relative to /backup/config directory";
pub const IMPORT_FAILED: &str = "Failed to import config";
pub const IMPORT_V2_FAILED: &str = "Failed to get watches";
/// Our text for an export or import body that is not a JSON object.
pub const PARSE_FAILED: &str = "Failed to parse request";

/// The scan-status event types, in the order they are listed.
const SCAN_STATUS_TYPES: [(&str, &str); 4] = [
    ("done", "Scan completed"),
    ("failed", "Scan failed"),
    ("partial", "Scan partially completed"),
    ("not_supported", "Scan not supported"),
];

pub fn routes() -> Router<SharedState> {
    let r404 = || async { router_404() };
    Router::new()
        .route(
            "/xray/api/v1/internal/events/domains",
            get(list_domains).fallback(r404),
        )
        .route(
            "/xray/api/v1/configuration/export",
            post(export).fallback(r404),
        )
        .route(
            "/xray/api/v1/configuration/import",
            post(import_v1).fallback(r404),
        )
        .route(
            "/xray/api/v2/import/configuration",
            post(import_v2).fallback(r404),
        )
}

/// The payload a scan-finished webhook of `status` carries (an example).
pub fn payload_sample(status: &str) -> Value {
    json!({
        "domain": "xray_scan_status",
        "event_type": status,
        "data": {
            "repo_key": "example-repo-local",
            "path": "example/1.0.0/example-1.0.0.tgz",
            "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
        },
        "overall": {
            "status": status.to_ascii_uppercase(),
            "time": "2026-01-01T00:00:00Z",
        },
    })
}

/// Every event domain we list.
pub fn domains() -> Value {
    let types: Vec<Value> = SCAN_STATUS_TYPES
        .iter()
        .map(|(id, desc)| {
            json!({
                "id": id,
                "name": desc,
                "description": format!("{desc} (overall status {})", id.to_ascii_uppercase()),
                "payload_sample": payload_sample(id).to_string(),
            })
        })
        .collect();
    json!([{
        "id": "xray_scan_status",
        "name": "Xray Scan Status",
        "description": "Fired when the scan of an artifact, build or release bundle finishes",
        "event_types": types,
    }])
}

async fn list_domains(_: XrayAdmin) -> Response {
    Json(domains()).into_response()
}

/// The `info` of an export started at unix second `ts`.
pub fn export_info(ts: i64) -> String {
    format!("Successfully exported config to file {XRAY_ID}_xray_exported_config_{ts}.zip under {EXPORT_DIR}")
}

/// A body that is empty or a JSON object; anything else is refused.
fn object_body(body: &[u8]) -> Result<Value, XrayError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err(XrayError::new(StatusCode::BAD_REQUEST, PARSE_FAILED)),
    }
}

async fn export(_: XrayAdmin, body: Bytes) -> Result<Response, XrayError> {
    object_body(&body)?;
    Ok(info(
        StatusCode::OK,
        export_info(chrono::Utc::now().timestamp()),
    ))
}

/// `src_path` must be set, not blank, relative and without `..`.
pub fn check_src_path(body: &Value) -> Result<String, XrayError> {
    let path = body
        .get("src_path")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if path.is_empty() {
        return Err(XrayError::new(StatusCode::BAD_REQUEST, SRC_BLANK));
    }
    let absolute = path.starts_with('/') || path.starts_with('\\') || path.contains(':');
    let escapes = path.split(['/', '\\']).any(|seg| seg == "..");
    if absolute || escapes {
        return Err(XrayError::new(StatusCode::BAD_REQUEST, SRC_NOT_RELATIVE));
    }
    Ok(path.to_string())
}

/// The shared checks of both imports; `failed` is the answer for a path
/// that passes them (no backup directory exists here).
fn import(headers: &HeaderMap, body: &[u8], failed: &str) -> Result<Response, XrayError> {
    require_json_type(headers)?;
    check_src_path(&object_body(body)?)?;
    Err(XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, failed))
}

async fn import_v1(_: XrayAdmin, headers: HeaderMap, body: Bytes) -> Result<Response, XrayError> {
    import(&headers, &body, IMPORT_FAILED)
}

async fn import_v2(_: XrayAdmin, headers: HeaderMap, body: Bytes) -> Result<Response, XrayError> {
    import(&headers, &body, IMPORT_V2_FAILED)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header;

    fn err(r: Result<impl std::fmt::Debug, XrayError>) -> (StatusCode, String) {
        let e = r.unwrap_err();
        (e.status, e.message)
    }

    #[test]
    fn scan_status_domain_lists_the_four_types_with_matching_samples() {
        let d = domains();
        let dom = d
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == "xray_scan_status")
            .unwrap();
        assert_eq!(dom["name"], "Xray Scan Status");
        let types = dom["event_types"].as_array().unwrap();
        let ids: Vec<&str> = types.iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["done", "failed", "partial", "not_supported"]);
        for t in types {
            let sample: Value =
                serde_json::from_str(t["payload_sample"].as_str().unwrap()).unwrap();
            assert_eq!(
                sample["overall"]["status"],
                t["id"].as_str().unwrap().to_ascii_uppercase()
            );
        }
    }

    #[test]
    fn export_info_has_the_original_shape() {
        assert_eq!(
            export_info(1765000000),
            "Successfully exported config to file jfxr@arsenal_xray_exported_config_\
             1765000000.zip under {XRAY_HOME}/var/work/server/backup/config/"
        );
    }

    #[test]
    fn export_body_must_be_an_object_or_empty() {
        assert!(object_body(b"").is_ok());
        assert!(object_body(br#"{"export_all":false}"#).is_ok());
        assert_eq!(
            err(object_body(b"[1]")),
            (StatusCode::BAD_REQUEST, PARSE_FAILED.into())
        );
        assert_eq!(
            err(object_body(b"nope")),
            (StatusCode::BAD_REQUEST, PARSE_FAILED.into())
        );
    }

    #[test]
    fn src_path_validation_uses_the_original_texts() {
        let blank = (StatusCode::BAD_REQUEST, SRC_BLANK.to_string());
        let rel = (StatusCode::BAD_REQUEST, SRC_NOT_RELATIVE.to_string());
        assert_eq!(err(check_src_path(&json!({}))), blank);
        assert_eq!(err(check_src_path(&json!({"src_path": "  "}))), blank);
        assert_eq!(err(check_src_path(&json!({"src_path": 3}))), blank);
        assert_eq!(
            err(check_src_path(&json!({"src_path": "/etc/passwd"}))),
            rel
        );
        assert_eq!(err(check_src_path(&json!({"src_path": "../x.zip"}))), rel);
        assert_eq!(err(check_src_path(&json!({"src_path": "a/../../x"}))), rel);
        assert_eq!(err(check_src_path(&json!({"src_path": "C:\\x.zip"}))), rel);
        assert_eq!(
            check_src_path(&json!({"src_path": "sub/x..zip"})).unwrap(),
            "sub/x..zip"
        );
    }

    #[test]
    fn imports_check_type_then_path_then_fail_on_the_missing_file() {
        let mut json_h = HeaderMap::new();
        json_h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        assert_eq!(
            err(import(&HeaderMap::new(), b"{}", IMPORT_FAILED)).0,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            err(import(&json_h, br#"{"src_path":""}"#, IMPORT_FAILED)),
            (StatusCode::BAD_REQUEST, SRC_BLANK.into())
        );
        assert_eq!(
            err(import(&json_h, br#"{"src_path":"x.zip"}"#, IMPORT_FAILED)),
            (StatusCode::INTERNAL_SERVER_ERROR, IMPORT_FAILED.into())
        );
        assert_eq!(
            err(import(
                &json_h,
                br#"{"src_path":"x.zip"}"#,
                IMPORT_V2_FAILED
            )),
            (StatusCode::INTERNAL_SERVER_ERROR, IMPORT_V2_FAILED.into())
        );
    }

    #[tokio::test]
    async fn the_routes_need_an_admin() {
        use tower::ServiceExt;
        let app = crate::compat::router(
            &crate::compat::tests::test_state(),
            crate::compat::tests::test_native(),
        )
        .with_state(crate::compat::tests::test_state());
        for (m, p) in [
            ("GET", "/xray/api/v1/internal/events/domains"),
            ("POST", "/xray/api/v1/configuration/export"),
            ("POST", "/xray/api/v1/configuration/import"),
            ("POST", "/xray/api/v2/import/configuration"),
        ] {
            let req = axum::http::Request::builder()
                .method(m)
                .uri(p)
                .body(axum::body::Body::empty())
                .unwrap();
            let r = app.clone().oneshot(req).await.unwrap();
            assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{m} {p}");
        }
    }
}
