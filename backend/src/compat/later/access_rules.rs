//! Access guard rails of the original that the access wave's handlers do not
//! enforce (PLAN-rest R.1, REQ-LATER-MISC-030, 031, 032, 036, 038). Pure
//! functions; each access handler calls one with a one-line hook.

/// The longest token `scope` the original issues (REQ-LATER-MISC-030: the
/// boundary is "at most 500" despite the message's wording).
pub const MAX_SCOPE_LEN: usize = 500;

/// `Some(message)` when a token request's `scope` is too long.
pub fn scope_too_long(scope: Option<&str>) -> Option<&'static str> {
    scope
        .filter(|s| s.chars().count() > MAX_SCOPE_LEN)
        .map(|_| "scope must be less than 500 characters")
}

/// The message for a project update whose body `project_key` differs from the
/// path (REQ-LATER-MISC-031).
pub const PROJECT_KEY_MISMATCH: &str =
    "project key mismatch requested project key doesn't match the body project key";

/// The smallest project storage quota other than "no quota" (-1).
pub const MIN_PROJECT_QUOTA: i64 = 1_073_741_824;

/// `Some(message)` when a project quota is below the 1 GiB floor
/// (REQ-LATER-MISC-036). `-1` (no quota) is allowed.
pub fn quota_below_floor(quota: i64) -> Option<String> {
    (quota != -1 && quota < MIN_PROJECT_QUOTA).then(|| {
        format!("Project Quota cannot be lower than `{MIN_PROJECT_QUOTA}` bytes. Input: {quota}")
    })
}

/// The longest environment name (REQ-LATER-MISC-032).
pub const MAX_ENVIRONMENT_NAME: usize = 32;

/// `Some(message)` when an environment name is too long.
pub fn environment_name_too_long(name: &str) -> Option<&'static str> {
    (name.chars().count() > MAX_ENVIRONMENT_NAME)
        .then_some("Stage/Environment name too long (must be 32 char max)")
}

/// The `409` message for an environment name that is taken (ignoring case).
pub fn environment_taken(name: &str) -> String {
    format!(
        "Could not insert/update stage/environment with name `{name}`; \
         stage/environment with the same name already exists"
    )
}

/// The `409` message for deleting an environment a repository still uses.
pub fn environment_attached(name: &str) -> String {
    format!("Could not remove stage `{name}` stage is attached to resource")
}

/// The `400` message for `platform_auditor` combined with `admin`.
pub const AUDITOR_EXCLUSIVE: &str = "platform auditor role cannot be combined with any other role";

/// `Some(message)` when a user body asks for both roles (REQ-LATER-MISC-038).
pub fn auditor_conflict(admin: bool, auditor: bool) -> Option<&'static str> {
    (admin && auditor).then_some(AUDITOR_EXCLUSIVE)
}

/// What a platform auditor (not an admin) may do with an Access request:
/// `Some(true)` read allowed, `Some(false)` refused with 403 "Forbidden",
/// `None` not an auditor-governed route (the handler decides).
pub fn auditor_may(method: &axum::http::Method, path: &str) -> Option<bool> {
    let p = path.trim_end_matches('/');
    let governed = [
        "/access/api/v1/projects",
        "/access/api/v2/users",
        "/access/api/v2/groups",
        "/access/api/v2/permissions",
    ]
    .iter()
    .any(|g| p == *g || p.starts_with(&format!("{g}/")));
    if !governed {
        return None;
    }
    Some(method == axum::http::Method::GET || method == axum::http::Method::HEAD)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Method;

    #[test]
    fn scope_boundary_is_500() {
        let s500 = "g".repeat(500);
        let s501 = "g".repeat(501);
        assert_eq!(scope_too_long(Some(&s500)), None);
        assert_eq!(
            scope_too_long(Some(&s501)),
            Some("scope must be less than 500 characters")
        );
        assert_eq!(scope_too_long(None), None);
    }

    #[test]
    fn quota_floor_is_one_gib() {
        assert_eq!(quota_below_floor(-1), None);
        assert_eq!(quota_below_floor(MIN_PROJECT_QUOTA), None);
        assert_eq!(
            quota_below_floor(1).as_deref(),
            Some("Project Quota cannot be lower than `1073741824` bytes. Input: 1")
        );
        assert!(quota_below_floor(MIN_PROJECT_QUOTA - 1).is_some());
        assert!(quota_below_floor(0).is_some());
    }

    #[test]
    fn environment_names() {
        assert_eq!(environment_name_too_long(&"A".repeat(32)), None);
        assert!(environment_name_too_long(&"A".repeat(33)).is_some());
        assert_eq!(
            environment_taken("dev1"),
            "Could not insert/update stage/environment with name `dev1`; \
             stage/environment with the same name already exists"
        );
        assert_eq!(
            environment_attached("QA"),
            "Could not remove stage `QA` stage is attached to resource"
        );
    }

    #[test]
    fn auditor_rules() {
        assert_eq!(auditor_conflict(true, true), Some(AUDITOR_EXCLUSIVE));
        assert_eq!(auditor_conflict(false, true), None);
        assert_eq!(auditor_conflict(true, false), None);
        assert_eq!(
            auditor_may(&Method::GET, "/access/api/v1/projects"),
            Some(true)
        );
        assert_eq!(
            auditor_may(&Method::GET, "/access/api/v2/users/x"),
            Some(true)
        );
        assert_eq!(
            auditor_may(&Method::POST, "/access/api/v2/groups"),
            Some(false)
        );
        assert_eq!(auditor_may(&Method::GET, "/access/api/v1/roles"), None);
        assert_eq!(auditor_may(&Method::GET, "/access/api/v1/projectsx"), None);
    }
}
