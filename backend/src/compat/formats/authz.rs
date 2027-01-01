//! Explicit permission checks for the package-client APIs.
//!
//! The client routes are merged outside the compat auth layer
//! ([`super::client_routes`]), so every handler authorises itself. Reads
//! go through [`super::lang::readable`] (the storage API with the caller's
//! credentials). A handler that changes state the content layer does not
//! see (a Terraform workspace lock, a cargo yank, a key pair) asks
//! [`permit`] first. Like `access::reach` on `arsenal/main` (R20/R21),
//! [`permit`] decides `read` before anything else and answers a repository
//! the caller cannot see exactly like one that does not exist.
//!
//! The format listings select `artifacts` rows of a whole repository, which
//! the MVP's path-scoped permission targets cannot filter.
//! [`whole_repository`] refuses them to a caller whose read on the
//! repository comes only from a path-scoped target (review finding 2).

use std::sync::OnceLock;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use crate::api::middleware::auth::AuthExtension;
use crate::api::SharedState;
use crate::compat::auth::CompatAuthState;
use crate::compat::content::access::{self, MultiDelete};
use crate::compat::error::ArtifactoryError;
use crate::compat::security::path_grants::PathGrant;
use crate::compat::security::permissions::path_scoped;

struct Ctx {
    state: SharedState,
    auth: CompatAuthState,
}

static CTX: OnceLock<Ctx> = OnceLock::new();

/// Register the state the checks resolve callers with (called once from
/// [`super::client_routes`]). Before it, every [`permit`] fails closed.
pub fn install(state: &SharedState) {
    if CTX.get().is_none() {
        let _ = CTX.set(Ctx {
            state: state.clone(),
            auth: CompatAuthState::new(state),
        });
    }
}

/// How a refused check is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The caller cannot see the repository (or it does not exist), and
    /// presented no credential: `401`.
    Unauthenticated,
    /// The caller cannot see the repository (or it does not exist): the
    /// handler's own "not found" answer.
    Hidden,
    /// The caller sees the repository but may not `action`: `403`.
    Forbidden,
}

/// The pure half of [`permit`].
pub fn refusal(outcome: MultiDelete, authenticated: bool) -> Option<Refusal> {
    match outcome {
        MultiDelete::Allowed => None,
        MultiDelete::Refused => Some(Refusal::Forbidden),
        MultiDelete::Hidden if authenticated => Some(Refusal::Hidden),
        MultiDelete::Hidden => Some(Refusal::Unauthenticated),
    }
}

/// The response of a refusal; `hidden` is the handler's "not found".
pub fn answer(refusal: Refusal, action: &str, key: &str, hidden: Response) -> Response {
    match refusal {
        Refusal::Hidden => hidden,
        Refusal::Unauthenticated => ArtifactoryError::unauthorized("Unauthorized").into_response(),
        Refusal::Forbidden => ArtifactoryError::forbidden(format!(
            "Not enough permissions to {action} in repository '{key}'"
        ))
        .into_response(),
    }
}

/// What a granted [`permit`] found: the repository and the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permitted {
    pub repo_id: Uuid,
    /// `None` for an anonymous caller.
    pub user_id: Option<Uuid>,
}

/// The caller of `headers` and its path-scoped grant on `path`.
async fn resolve(
    ctx: &Ctx,
    headers: &HeaderMap,
    path: &str,
) -> Result<(Option<AuthExtension>, PathGrant), Response> {
    let mut probe = Request::new(Body::empty());
    *probe.headers_mut() = headers.clone();
    let grant = access::prepare(&ctx.state, &ctx.auth, &mut probe, path, None)
        .await?
        .unwrap_or_default();
    let (parts, _) = probe.into_parts();
    let user = access::caller(&ctx.auth, &grant, &parts).await?;
    Ok((user, grant))
}

/// Why [`decide`] refused.
pub enum Denied {
    /// The decision; [`answer`] turns it into a response.
    Refused(Refusal),
    /// A presented credential that does not resolve: the answer to send.
    Respond(Response),
}

/// Whether the caller of `headers` may `action` (`read`, `write`,
/// `delete`) `path` of repository `key`. `read` is decided first, so a
/// repository the caller cannot see and one that does not exist give the
/// same [`Refusal`]. `path` empty means the whole repository: a path-scoped
/// target never grants that, only a repository-wide one. Before
/// [`install`] every caller is refused as if the repository were hidden.
pub async fn decide(
    headers: &HeaderMap,
    key: &str,
    action: &str,
    path: &str,
) -> Result<Permitted, Denied> {
    let Some(ctx) = CTX.get() else {
        return Err(Denied::Refused(Refusal::Hidden));
    };
    let (user, grant) = resolve(ctx, headers, path).await.map_err(Denied::Respond)?;
    let paths = [path.to_string()];
    let outcome = access::reach(&ctx.state, user.as_ref(), &grant, key, action, &paths).await;
    let decided = match &outcome {
        Ok(_) => MultiDelete::Allowed,
        Err(o) => *o,
    };
    match refusal(decided, user.is_some()) {
        None => Ok(Permitted {
            repo_id: outcome.map(|(id, _)| id).unwrap_or_default(),
            user_id: user.map(|u| u.user_id),
        }),
        Some(r) => Err(Denied::Refused(r)),
    }
}

/// [`decide`], answered: `hidden` is the handler's answer for a repository
/// the caller cannot see or that does not exist.
pub async fn permit(
    headers: &HeaderMap,
    key: &str,
    action: &str,
    path: &str,
    hidden: impl FnOnce() -> Response,
) -> Result<Permitted, Response> {
    decide(headers, key, action, path)
        .await
        .map_err(|denied| match denied {
            Denied::Refused(r) => answer(r, action, key, hidden()),
            Denied::Respond(resp) => resp,
        })
}

/// The caller of `headers` when it is an unscoped administrator: `401`
/// anonymous, `403` otherwise (the rule of `CompatAdmin`, for client routes
/// outside the compat auth layer, such as `POST api/cargo/<key>/init`).
pub async fn admin(headers: &HeaderMap) -> Result<AuthExtension, Response> {
    let unauthorized =
        || ArtifactoryError::unauthorized("Authentication is required").into_response();
    let Some(ctx) = CTX.get() else {
        return Err(unauthorized());
    };
    let (user, _) = resolve(ctx, headers, "").await?;
    let user = user.ok_or_else(unauthorized)?;
    match crate::compat::auth::unscoped_admin_refusal(&user) {
        None => Ok(user),
        Some(message) => Err(ArtifactoryError::forbidden(message).into_response()),
    }
}

/// Whether the caller of `headers` cannot see repository `key` at all (or
/// it does not exist): a handler then gives the request back to the native
/// route, which answers exactly as for a missing repository, instead of
/// answering anything about the repository itself (review finding 3).
pub async fn hidden(headers: &HeaderMap, key: &str) -> bool {
    matches!(
        decide(headers, key, "read", "").await,
        Err(Denied::Refused(Refusal::Hidden | Refusal::Unauthenticated))
    )
}

/// `Err(403)` when the caller's read of repository `key` comes only from a
/// path-scoped permission target: a format listing covers every path of
/// the repository and cannot be filtered by such a target, so it is
/// refused rather than leak names under excluded paths. Free when no
/// path-scoped target exists.
pub async fn whole_repository(headers: &HeaderMap, key: &str) -> Result<(), Response> {
    let Some(ctx) = CTX.get() else {
        return Ok(());
    };
    if path_scoped(&ctx.state.db).await.targets.is_empty() {
        return Ok(());
    }
    match permit(headers, key, "read", "", || {
        ArtifactoryError::not_found("Not Found").into_response()
    })
    .await
    {
        Err(r) if r.status() == StatusCode::FORBIDDEN => Err(r),
        _ => Ok(()),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_missing_answer_alike() {
        assert_eq!(refusal(MultiDelete::Allowed, false), None);
        assert_eq!(
            refusal(MultiDelete::Refused, true),
            Some(Refusal::Forbidden)
        );
        assert_eq!(refusal(MultiDelete::Hidden, true), Some(Refusal::Hidden));
        assert_eq!(
            refusal(MultiDelete::Hidden, false),
            Some(Refusal::Unauthenticated)
        );
    }

    #[test]
    fn answers_have_the_expected_status() {
        let nf = || ArtifactoryError::not_found("gone").into_response();
        assert_eq!(
            answer(Refusal::Hidden, "write", "k", nf()).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            answer(Refusal::Unauthenticated, "write", "k", nf()).status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            answer(Refusal::Forbidden, "write", "k", nf()).status(),
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn uninstalled_checks_fail_closed() {
        if CTX.get().is_some() {
            return;
        }
        let headers = HeaderMap::new();
        let r = permit(&headers, "k", "write", "", || {
            ArtifactoryError::not_found("x").into_response()
        })
        .await;
        assert_eq!(r.unwrap_err().status(), StatusCode::NOT_FOUND);
        assert!(whole_repository(&headers, "k").await.is_ok());
        assert!(hidden(&headers, "k").await);
    }
}
