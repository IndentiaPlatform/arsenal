//! `GET|PUT /v1/lifecycle/phase` and `PUT /v1/lifecycle/bounce`
//! (REQ-NEXUS-SYSTEM-018).
//!
//! Arsenal has no staged lifecycle: a running server is always in Nexus's
//! last phase, `TASKS`. Reads are served anonymously (like the oracle);
//! moving to a known phase is accepted as a no-op, an unknown phase is
//! rejected with the exact Java texts.

use axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, put},
    Router,
};

use crate::compat::nexus::auth::NexusUser;
use crate::compat::nexus::error::NexusError;

pub const PHASE: &str = "/service/rest/v1/lifecycle/phase";
pub const BOUNCE: &str = "/service/rest/v1/lifecycle/bounce";

/// The phase a running server reports.
pub const RUNNING_PHASE: &str = "TASKS";

/// `org.sonatype.nexus.common.app.ManagedLifecycle.Phase`, in order.
const PHASES: [&str; 11] = [
    "OFF",
    "KERNEL",
    "STORAGE",
    "RESTORE",
    "UPGRADE",
    "SCHEMAS",
    "EVENTS",
    "SECURITY",
    "SERVICES",
    "REPOSITORIES",
    "TASKS",
];

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(PHASE, get(get_phase).put(put_phase))
        .route(BOUNCE, put(bounce))
}

async fn get_phase() -> Response {
    (
        [(header::CONTENT_TYPE, "text/plain")],
        RUNNING_PHASE.to_string(),
    )
        .into_response()
}

async fn put_phase(user: NexusUser, body: String) -> Response {
    change(user, "moving to", &body)
}

async fn bounce(user: NexusUser, body: String) -> Response {
    change(user, "bouncing", &body)
}

/// Validate the requested phase like Nexus (`Phase.valueOf`), then do
/// nothing: there is no phase to move to.
fn change(NexusUser(user): NexusUser, verb: &str, body: &str) -> Response {
    // A scoped or repository-restricted token of an admin is not an admin
    // credential.
    let unrestricted = matches!(
        user.allowed_repo_ids,
        crate::models::access_scope::AccessScope::Admin
    );
    if !(user.is_admin && user.has_scope("admin") && unrestricted) {
        return NexusError::siesta(StatusCode::FORBIDDEN).into_response();
    }
    match phase_error(verb, body) {
        Some(err) => err.into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

/// `None` for a known phase, else the 500 text Nexus answers.
fn phase_error(verb: &str, requested: &str) -> Option<NexusError> {
    let requested = requested.trim();
    (!PHASES.contains(&requested)).then(|| {
        NexusError::xo_text(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Problem {verb} phase {requested}: java.lang.IllegalArgumentException: \
                 No enum constant org.sonatype.nexus.common.app.ManagedLifecycle.Phase.{requested}"
            ),
        )
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::middleware::auth::AuthExtension;
    use crate::compat::nexus::auth::NexusPrincipal;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    async fn call(
        method: &str,
        path: &str,
        body: &str,
        principal: Option<NexusPrincipal>,
    ) -> (StatusCode, Option<String>, String) {
        let app: Router = routes();
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::from(body.to_string()))
            .unwrap();
        if let Some(p) = principal {
            req.extensions_mut().insert(p);
        }
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let ctype = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string());
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded body
        let body = to_bytes(resp.into_body(), 4096).await.unwrap();
        (status, ctype, String::from_utf8(body.to_vec()).unwrap())
    }

    fn admin(is_admin: bool) -> Option<NexusPrincipal> {
        Some(NexusPrincipal::User(AuthExtension {
            username: "admin".into(),
            is_admin,
            // an interactive login: no repository restriction
            allowed_repo_ids: crate::models::access_scope::AccessScope::Admin,
            ..Default::default()
        }))
    }

    #[tokio::test]
    async fn get_phase_is_tasks_in_plain_text() {
        let (s, ct, body) = call("GET", PHASE, "", None).await;
        assert_eq!(s, StatusCode::OK);
        assert!(ct.unwrap().starts_with("text/plain"));
        assert_eq!(body, "TASKS");
    }

    #[tokio::test]
    async fn put_known_phase_is_a_no_op() {
        for phase in ["TASKS", "TASKS\n", "KERNEL"] {
            let (s, _, body) = call("PUT", PHASE, phase, admin(true)).await;
            assert_eq!(s, StatusCode::NO_CONTENT, "{phase:?}");
            assert!(body.is_empty());
        }
        assert_eq!(call("GET", PHASE, "", None).await.2, "TASKS");
    }

    #[tokio::test]
    async fn unknown_phase_gets_the_java_text() {
        let e = "java.lang.IllegalArgumentException: No enum constant \
                 org.sonatype.nexus.common.app.ManagedLifecycle.Phase.BOGUS";
        for (path, verb) in [(PHASE, "moving to"), (BOUNCE, "bouncing")] {
            let (s, ct, body) = call("PUT", path, "BOGUS", admin(true)).await;
            assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
            assert!(ct.unwrap().starts_with("text/plain"));
            assert_eq!(
                body,
                format!("ValidationErrorXO{{id='*', message='Problem {verb} phase BOGUS: {e}'}}")
            );
        }
    }

    #[tokio::test]
    async fn changing_phase_needs_an_admin() {
        assert_eq!(
            call("PUT", PHASE, "TASKS", None).await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call("PUT", BOUNCE, "TASKS", admin(false)).await.0,
            StatusCode::FORBIDDEN
        );
    }
}
