//! Xray License Studio (REQ-LATER-MISC-041, 057, 058).
//!
//! - The documented public routes (`POST /xray/api/v1/licenses`,
//!   `.../licenses/bulk`, `DELETE /xray/api/v1/licenses`,
//!   `POST /xray/ui/copyrights`) are not served on the original: the router
//!   404 (REQ-LATER-MISC-041).
//! - The real write routes `licenses/assign`, `licenses/assignBulk` and
//!   `copyrights/assign` validate in this order: authentication (`401`, by
//!   the [`CompatUser`] extractor before the body is read), body binding
//!   (`415` with the route's error), licence name against the licence
//!   database (`415` "License name is not valid"), component (`404`).
//!   Any other method gets `404` (REQ-LATER-MISC-057).
//! - The fork keeps no Xray component index, so no component is known: a
//!   request that passes validation always ends in the unknown-component
//!   answer, and nothing is stored. `DELETE licenses/assign` likewise answers
//!   `415` "Failed to delete license to component" (REQ-LATER-MISC-058,
//!   observed part).

use std::collections::HashSet;
use std::sync::OnceLock;

use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use axum::Router;
use serde_json::Value;

use super::edge::router_404;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;

/// Licence identifiers the licence database knows (SPDX ids).
const LICENSES: &str = include_str!("spdx_licenses.txt");

pub const ASSIGN_FAILED: &str = "Failed to add license to component";
pub const ASSIGN_BULK_FAILED: &str = "Failed to add license to multiple components";
pub const COPYRIGHTS_FAILED: &str = "Failed to set copyrights to component";
pub const UNASSIGN_FAILED: &str = "Failed to delete license to component";
pub const LICENSE_NAME_INVALID: &str = "License name is not valid";

/// The three License Studio write routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    Assign,
    AssignBulk,
    Copyrights,
}

impl Write {
    /// The route's error when the body does not bind or the component is
    /// unknown.
    pub fn failure(self) -> &'static str {
        match self {
            Self::Assign => ASSIGN_FAILED,
            Self::AssignBulk => ASSIGN_BULK_FAILED,
            Self::Copyrights => COPYRIGHTS_FAILED,
        }
    }
}

fn license_db() -> &'static HashSet<String> {
    static DB: OnceLock<HashSet<String>> = OnceLock::new();
    DB.get_or_init(|| {
        LICENSES
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_ascii_lowercase)
            .collect()
    })
}

/// Whether `name` is a licence the licence database knows (case-insensitive).
pub fn is_known_license(name: &str) -> bool {
    license_db().contains(&name.trim().to_ascii_lowercase())
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// The licence `name` of a bound `licenses/assign[Bulk]` body.
fn bound_license(body: &Value) -> Option<&str> {
    let license = body.get("license").filter(|l| l.is_object())?;
    str_field(license, "name")
}

fn is_component(v: &Value) -> bool {
    v.is_object() && str_field(v, "package_id").is_some() && str_field(v, "version").is_some()
}

/// What a body asks for once it binds: the licence name to validate (none
/// for copyrights). `None` = the body does not bind.
pub fn bind(route: Write, raw: &[u8]) -> Option<Option<String>> {
    let body: Value = serde_json::from_slice(raw).ok()?;
    match route {
        Write::Assign => {
            if !body.get("component").is_some_and(is_component) {
                return None;
            }
            bound_license(&body).map(|n| Some(n.to_owned()))
        }
        Write::AssignBulk => {
            let comps = body.get("components").and_then(Value::as_array)?;
            if comps.is_empty() || !comps.iter().all(is_component) {
                return None;
            }
            bound_license(&body).map(|n| Some(n.to_owned()))
        }
        Write::Copyrights => {
            str_field(&body, "component_id").filter(|id| !id.is_empty())?;
            body.get("copyrights").and_then(Value::as_array)?;
            Some(None)
        }
    }
}

/// The answer for an authenticated write: the validation chain, ending in
/// the unknown-component `404` (no Xray component index in the fork).
pub fn answer(route: Write, raw: &[u8]) -> XrayError {
    let unsupported = |msg: &str| XrayError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, msg);
    match bind(route, raw) {
        None => unsupported(route.failure()),
        Some(Some(name)) if !is_known_license(&name) => unsupported(LICENSE_NAME_INVALID),
        Some(_) => XrayError::new(StatusCode::NOT_FOUND, route.failure()),
    }
}

/// A store for writes that pass validation (the Xray component index of
/// wave scan, set by `compat::xray::licenses`); without one, every such write
/// ends in the unknown-component `404`.
pub type Resolver = std::sync::Arc<
    dyn Fn(Write, Bytes) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>>
        + Send
        + Sync,
>;

static RESOLVER: OnceLock<Resolver> = OnceLock::new();

/// Installs the [`Resolver`] (first caller wins).
pub fn set_resolver(r: Resolver) {
    let _ = RESOLVER.set(r);
}

async fn write(route: Write, body: Bytes) -> Response {
    let e = answer(route, &body);
    match RESOLVER.get() {
        Some(r) if e.status == StatusCode::NOT_FOUND => r(route, body).await,
        _ => e.into_response(),
    }
}

async fn assign(_: CompatUser, body: Bytes) -> Response {
    write(Write::Assign, body).await
}

async fn assign_bulk(_: CompatUser, body: Bytes) -> Response {
    write(Write::AssignBulk, body).await
}

async fn copyrights(_: CompatUser, body: Bytes) -> Response {
    write(Write::Copyrights, body).await
}

async fn unassign(_: CompatUser) -> Response {
    XrayError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, UNASSIGN_FAILED).into_response()
}

const X: &str = "/xray/api/v1";

/// Routes behind the compat auth layer, merged by [`super::routes`].
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let r404 = || any(|| async { router_404() });
    Router::new()
        .route(&format!("{X}/licenses"), r404())
        .route(&format!("{X}/licenses/bulk"), r404())
        .route("/xray/ui/copyrights", r404())
        .route(
            &format!("{X}/licenses/assign"),
            post(assign)
                .delete(unassign)
                .fallback(|| async { router_404() }),
        )
        .route(
            &format!("{X}/licenses/assignBulk"),
            post(assign_bulk).fallback(|| async { router_404() }),
        )
        .route(
            &format!("{X}/copyrights/assign"),
            post(copyrights).fallback(|| async { router_404() }),
        )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::later::edge::tests::parts;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    const COMP: &str =
        r#"{"package_id":"npm://x","comp_name":"x","pkg_type":"npm","version":"1.0.0"}"#;

    fn assign_body(name: &str) -> String {
        format!(
            r#"{{"component":{COMP},"license":{{"full_name":"f","name":"{name}","references":[],"aliases":[]}}}}"#
        )
    }

    fn status_msg(e: XrayError) -> (StatusCode, String) {
        (e.status, e.message)
    }

    #[test]
    fn licence_database_is_case_insensitive_and_skips_comments() {
        assert!(is_known_license("MIT"));
        assert!(is_known_license("apache-2.0"));
        assert!(is_known_license(" BSD-3-Clause "));
        assert!(!is_known_license("EP-NOPE-ZZ"));
        assert!(!is_known_license(
            "# SPDX licence identifiers the License Studio accepts as a licence `name`"
        ));
        assert!(!is_known_license(""));
    }

    #[test]
    fn unbound_bodies_answer_the_route_error() {
        for (route, raw) in [
            (Write::Assign, "{}"),
            (Write::Assign, "not json"),
            (
                Write::Assign,
                r#"{"component":{},"license":{"name":"MIT"}}"#,
            ),
            (Write::AssignBulk, "{}"),
            (
                Write::AssignBulk,
                r#"{"components":[],"license":{"name":"MIT"}}"#,
            ),
            (Write::Copyrights, "{}"),
            (Write::Copyrights, r#"{"component_id":"","copyrights":[]}"#),
            (
                Write::Copyrights,
                r#"{"component_id":"npm://x:1","copyrights":"a"}"#,
            ),
        ] {
            assert_eq!(
                status_msg(answer(route, raw.as_bytes())),
                (
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    route.failure().to_owned()
                ),
                "{route:?} {raw}"
            );
        }
    }

    #[test]
    fn licence_name_is_checked_before_the_component() {
        let e = answer(Write::Assign, assign_body("EP-NOPE-ZZ").as_bytes());
        assert_eq!(
            status_msg(e),
            (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                LICENSE_NAME_INVALID.to_owned()
            )
        );
        let bulk = format!(r#"{{"components":[{COMP}],"license":{{"name":"nope-zz"}}}}"#);
        assert_eq!(
            answer(Write::AssignBulk, bulk.as_bytes()).message,
            LICENSE_NAME_INVALID
        );
    }

    #[test]
    fn valid_requests_end_in_unknown_component() {
        assert_eq!(
            status_msg(answer(Write::Assign, assign_body("MIT").as_bytes())),
            (StatusCode::NOT_FOUND, ASSIGN_FAILED.to_owned())
        );
        let bulk = format!(r#"{{"components":[{COMP},{COMP}],"license":{{"name":"MIT"}}}}"#);
        assert_eq!(
            status_msg(answer(Write::AssignBulk, bulk.as_bytes())),
            (StatusCode::NOT_FOUND, ASSIGN_BULK_FAILED.to_owned())
        );
        let c = r#"{"component_id":"npm://x:1","copyrights":["(c) x"]}"#;
        assert_eq!(
            status_msg(answer(Write::Copyrights, c.as_bytes())),
            (StatusCode::NOT_FOUND, COPYRIGHTS_FAILED.to_owned())
        );
    }

    async fn call(method: Method, path: &str, body: &str) -> (StatusCode, Option<String>, String) {
        let app: Router = routes();
        let resp = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap();
        parts(resp).await
    }

    #[tokio::test]
    async fn documented_public_routes_get_the_router_404() {
        for (m, p) in [
            (Method::POST, "/xray/api/v1/licenses"),
            (Method::POST, "/xray/api/v1/licenses/bulk"),
            (
                Method::DELETE,
                "/xray/api/v1/licenses?component_id=a&license=MIT",
            ),
            (Method::POST, "/xray/ui/copyrights"),
        ] {
            let (s, ct, body) = call(m, p, "{}").await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{p}");
            assert!(ct.unwrap().starts_with("text/plain"));
            assert_eq!(body, "404 page not found");
        }
    }

    #[tokio::test]
    async fn write_routes_refuse_get_and_anonymous() {
        for p in [
            "licenses/assign",
            "licenses/assignBulk",
            "copyrights/assign",
        ] {
            let path = format!("{X}/{p}");
            let (s, _, _) = call(Method::GET, &path, "").await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{p}");
            // no principal in the extensions = anonymous: 401 before the body
            let (s, _, _) = call(Method::POST, &path, "{}").await;
            assert_eq!(s, StatusCode::UNAUTHORIZED, "{p}");
        }
        let (s, _, _) = call(Method::DELETE, &format!("{X}/licenses/assign"), "{}").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
}
