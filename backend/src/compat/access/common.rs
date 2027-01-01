//! Shared helpers of the Access wave (plan task 0.4): the error envelope,
//! cursor paging, name validation and the admin / identity-scope checks.
//!
//! Everything here is side-effect free, so the routes built on it stay thin.

use axum::{
    extract::FromRequestParts,
    http::{request::Parts, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

use crate::api::middleware::auth::AuthExtension;
use crate::compat::auth::{unscoped_admin_refusal, CompatUser};
use crate::compat::error::AccessError;

/// An Access error answer: `{"errors":[{"code","message"}]}`.
pub fn access_error(status: StatusCode, message: impl Into<String>) -> Response {
    AccessError::new(status, message).into_response()
}

/// `?limit=N&cursor=C` of a cursor page.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct PageQuery {
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

/// One page of `items` (spec "cursor page"): sorted by `key`, starting
/// after `cursor` (the last key of the previous page), at most `limit`
/// long. The returned cursor is the page's last key, present only when more
/// items follow. A `limit` of `0` or none means "no cap".
pub fn page<T>(
    mut items: Vec<T>,
    key: impl Fn(&T) -> &str,
    query: &PageQuery,
) -> (Vec<T>, Option<String>) {
    items.sort_by(|a, b| key(a).cmp(key(b)));
    if let Some(after) = query.cursor.as_deref().filter(|c| !c.is_empty()) {
        items.retain(|item| key(item) > after);
    }
    match query.limit.filter(|n| *n > 0) {
        Some(limit) if items.len() > limit => {
            items.truncate(limit);
            let cursor = items.last().map(|item| key(item).to_string());
            (items, cursor)
        }
        _ => (items, None),
    }
}

/// Characters an Access name (group, permission, role) may not contain
/// (REQ-ACCESS-009: `/ \ : ; | ? < > * "` answer `400`).
const FORBIDDEN_NAME_CHARS: [char; 10] = ['/', '\\', ':', ';', '|', '?', '<', '>', '*', '"'];

/// Validate an Access name: non-empty, no forbidden character. `kind` names
/// the object in the message ("Group", "Permission", ...).
pub fn validate_name(kind: &str, name: &str) -> Result<(), AccessError> {
    if name.trim().is_empty() {
        return Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            format!("{kind} name must not be empty"),
        ));
    }
    if let Some(c) = name.chars().find(|c| FORBIDDEN_NAME_CHARS.contains(c)) {
        return Err(AccessError::new(
            StatusCode::BAD_REQUEST,
            format!("{kind} name '{name}' contains an illegal character '{c}'"),
        ));
    }
    Ok(())
}

/// The identity-read scope a non-admin token may carry (REQ-ACCESS-008).
pub const IDENTITIES_READ: &str = "system:identities:r";

/// Instance-wide admin, in the Access envelope (`403` otherwise).
pub fn require_admin(user: &AuthExtension) -> Result<(), AccessError> {
    match unscoped_admin_refusal(user) {
        None => Ok(()),
        Some(message) => Err(AccessError::new(StatusCode::FORBIDDEN, message)),
    }
}

/// Admin, or a token that was minted with exactly `scope`. A full
/// credential of a non-admin (no token scopes) does **not** pass: the scope
/// is an explicit grant on a token, never implied by `has_scope`'s
/// "unscoped means everything" rule.
pub fn require_admin_or_scope(user: &AuthExtension, scope: &str) -> Result<(), AccessError> {
    if require_admin(user).is_ok() || token_carries(user, scope) {
        Ok(())
    } else {
        Err(AccessError::new(
            StatusCode::FORBIDDEN,
            format!("Admin or a token with scope {scope} required"),
        ))
    }
}

/// A caller that may *read* identities (users, groups): an instance-wide
/// admin, or a token minted with [`IDENTITIES_READ`] (REQ-ACCESS-008).
/// Anonymous gets `401`, anyone else `403`. Writes keep `CompatAdmin`.
#[derive(Debug, Clone)]
pub struct IdentityReader(pub AuthExtension);

impl<S: Send + Sync> FromRequestParts<S> for IdentityReader {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let CompatUser(ext) = CompatUser::from_request_parts(parts, state).await?;
        require_admin_or_scope(&ext, IDENTITIES_READ).map_err(IntoResponse::into_response)?;
        Ok(Self(ext))
    }
}

fn token_carries(user: &AuthExtension, scope: &str) -> bool {
    user.scopes
        .as_ref()
        .is_some_and(|scopes| scopes.iter().any(|s| s == scope))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::access_scope::AccessScope;

    fn q(limit: Option<usize>, cursor: Option<&str>) -> PageQuery {
        PageQuery {
            limit,
            cursor: cursor.map(str::to_string),
        }
    }

    fn names(v: &[&'static str]) -> Vec<&'static str> {
        v.to_vec()
    }

    #[test]
    fn page_sorts_caps_and_continues_after_the_cursor() {
        let all = names(&["c", "a", "d", "b"]);
        let (p1, c1) = page(all.clone(), |s| s, &q(Some(2), None));
        assert_eq!(p1, ["a", "b"]);
        assert_eq!(c1.as_deref(), Some("b"));
        let (p2, c2) = page(all.clone(), |s| s, &q(Some(2), c1.as_deref()));
        assert_eq!(p2, ["c", "d"]);
        assert_eq!(c2, None, "no cursor when nothing follows");
        let (p3, c3) = page(all, |s| s, &q(Some(2), Some("d")));
        assert!(p3.is_empty());
        assert_eq!(c3, None);
    }

    #[test]
    fn page_without_or_with_zero_limit_returns_everything() {
        for query in [q(None, None), q(Some(0), None), q(Some(10), Some(""))] {
            let (p, c) = page(names(&["b", "a"]), |s| s, &query);
            assert_eq!(p, ["a", "b"]);
            assert_eq!(c, None);
        }
    }

    #[test]
    fn names_with_forbidden_characters_are_refused() {
        assert!(validate_name("Group", "dev-team_1.x@corp").is_ok());
        for bad in [
            "", "  ", "a/b", "a\\b", "a:b", "a;b", "a|b", "a?b", "a<b", "a>b", "a*b", "a\"b",
        ] {
            let err = validate_name("Group", bad).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{bad:?}");
        }
    }

    fn user(is_admin: bool, scopes: Option<&[&str]>) -> AuthExtension {
        AuthExtension {
            username: "u1".into(),
            is_admin,
            allowed_repo_ids: if is_admin {
                AccessScope::Admin
            } else {
                AccessScope::Restricted(Default::default())
            },
            scopes: scopes.map(|s| s.iter().map(|x| x.to_string()).collect()),
            ..Default::default()
        }
    }

    #[test]
    fn admin_check_refuses_non_admins() {
        assert!(require_admin(&user(true, None)).is_ok());
        let err = require_admin(&user(false, None)).unwrap_err();
        assert_eq!(err.status, StatusCode::FORBIDDEN);
    }

    async fn read_identities(principal: Option<AuthExtension>) -> StatusCode {
        use crate::compat::auth::CompatPrincipal;
        use axum::{body::Body, http::Request, routing::get, Router};
        use tower::ServiceExt;

        async fn handler(IdentityReader(u): IdentityReader) -> String {
            u.username
        }
        let app: Router = Router::new().route("/access/api/v2/users", get(handler));
        let mut req = Request::builder()
            .uri("/access/api/v2/users")
            .body(Body::empty())
            .unwrap();
        if let Some(ext) = principal {
            req.extensions_mut().insert(CompatPrincipal::User(ext));
        }
        app.oneshot(req).await.unwrap().status()
    }

    #[tokio::test]
    async fn identity_reader_admits_admins_and_the_read_scope_only() {
        assert_eq!(read_identities(None).await, StatusCode::UNAUTHORIZED);
        assert_eq!(
            read_identities(Some(user(true, None))).await,
            StatusCode::OK
        );
        assert_eq!(
            read_identities(Some(user(false, Some(&[IDENTITIES_READ])))).await,
            StatusCode::OK
        );
        for refused in [
            user(false, None),
            user(false, Some(&["applied-permissions/user"])),
        ] {
            assert_eq!(read_identities(Some(refused)).await, StatusCode::FORBIDDEN);
        }
    }

    #[test]
    fn identity_scope_must_be_carried_explicitly() {
        assert!(require_admin_or_scope(&user(true, None), IDENTITIES_READ).is_ok());
        assert!(
            require_admin_or_scope(&user(false, Some(&[IDENTITIES_READ])), IDENTITIES_READ).is_ok()
        );
        // A full credential of a non-admin is not the scope.
        for u in [
            user(false, None),
            user(false, Some(&["applied-permissions/user"])),
            user(false, Some(&["system:identities:w"])),
        ] {
            let err = require_admin_or_scope(&u, IDENTITIES_READ).unwrap_err();
            assert_eq!(err.status, StatusCode::FORBIDDEN);
        }
    }
}
