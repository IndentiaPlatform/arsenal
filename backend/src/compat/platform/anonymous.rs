//! Anonymous reach of the Access wave's routes (plan task 0.3).
//!
//! **Security-critical.** [`may_reach`] is one clause of
//! [`crate::compat::auth::anonymous_may_reach`]: a `true` here lets a request
//! without credentials through the compat auth layer as
//! [`crate::compat::auth::CompatPrincipal::Anonymous`]. The list is an exact
//! `(method, pattern)` table; there is no prefix rule that could widen with
//! a new route.
//!
//! Every handler behind an entry checks the principal itself where the
//! original authenticates part of the path's behaviour (the UI login and the
//! OIDC token exchange carry their credential in the body, `PATCH
//! /access/api/v1/config` only answers an empty body before authentication,
//! the event bus answers `401 AUTH_001` outside its health checks).

use axum::http::Method;

/// How an entry's path matches.
#[derive(Debug, Clone, Copy)]
enum Pattern {
    /// The path, exactly (a trailing `/` is ignored by the caller).
    Exact(&'static str),
    /// The prefix followed by one or more clean segments (see
    /// [`clean_tail`]).
    Under(&'static str),
}

/// Methods an entry accepts. `Read` is `GET` and `HEAD`, as the existing
/// anonymous reads of the compat layer are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Read,
    Post,
    Patch,
}

/// The table: `(verb, pattern, why)`.
const ENTRIES: &[(Verb, Pattern, &str)] = &[
    // PLATFORM-001, 002: liveness, readiness, service id, router health.
    (
        Verb::Read,
        Pattern::Exact("/artifactory/api/v1/system/liveness"),
        "PLATFORM-001",
    ),
    (
        Verb::Read,
        Pattern::Exact("/artifactory/api/v1/system/readiness"),
        "PLATFORM-001",
    ),
    (
        Verb::Read,
        Pattern::Exact("/artifactory/api/system/service_id"),
        "PLATFORM-002",
    ),
    (
        Verb::Read,
        Pattern::Exact("/router/api/v1/system/health"),
        "PLATFORM-001",
    ),
    // ACCESS-052, 064: Access system probes.
    (
        Verb::Read,
        Pattern::Exact("/access/api/v1/system/ping"),
        "ACCESS-052",
    ),
    (
        Verb::Read,
        Pattern::Exact("/access/api/v1/system/liveness"),
        "ACCESS-064",
    ),
    (
        Verb::Read,
        Pattern::Exact("/access/api/v1/system/readiness"),
        "ACCESS-064",
    ),
    (
        Verb::Read,
        Pattern::Exact("/access/api/v1/system/version"),
        "ACCESS-052",
    ),
    // PLATFORM-043, 046: event bus health, event service and JFConnect
    // probes. The rest of `/jfbus` answers 401 AUTH_001 in its handler.
    (
        Verb::Read,
        Pattern::Under("/jfbus/system/health"),
        "PLATFORM-046",
    ),
    (
        Verb::Read,
        Pattern::Exact("/event/api/v1/system/ping"),
        "PLATFORM-043",
    ),
    (
        Verb::Read,
        Pattern::Exact("/event/api/v1/system/liveness"),
        "PLATFORM-043",
    ),
    (
        Verb::Read,
        Pattern::Exact("/event/api/v1/system/readiness"),
        "PLATFORM-043",
    ),
    (
        Verb::Read,
        Pattern::Exact("/jfconnect/api/v1/system/liveness"),
        "PLATFORM-043",
    ),
    (
        Verb::Read,
        Pattern::Exact("/jfconnect/api/v1/system/readiness"),
        "PLATFORM-043",
    ),
    // PLATFORM-004: OneModel probes; GraphQL and the schema stay Bearer.
    (
        Verb::Read,
        Pattern::Exact("/onemodel/api/v1/system/ping"),
        "PLATFORM-004",
    ),
    (
        Verb::Read,
        Pattern::Exact("/onemodel/api/v1/system/liveness"),
        "PLATFORM-004",
    ),
    (
        Verb::Read,
        Pattern::Exact("/onemodel/api/v1/system/readiness"),
        "PLATFORM-004",
    ),
    // ACCESS-046: OIDC token exchange, the credential is in the body.
    (
        Verb::Post,
        Pattern::Exact("/access/api/v1/oidc/token"),
        "ACCESS-046",
    ),
    // PLATFORM-038, 039: OpenID gateway; the handler validates the query
    // before anything else.
    (
        Verb::Read,
        Pattern::Under("/artifactory/api/system/gateway/openid"),
        "PLATFORM-038",
    ),
    // PLATFORM-039: the OpenID token exchange answers 415/401 itself; the
    // client credential is in the form body and nothing is ever issued.
    (
        Verb::Post,
        Pattern::Exact("/artifactory/api/system/gateway/openid/token"),
        "PLATFORM-039",
    ),
    // UI gateway login, the credential is in the body.
    (
        Verb::Post,
        Pattern::Exact("/ui/api/v1/ui/auth/login"),
        "ACCESS-059",
    ),
    // ACCESS-114: an empty body answers 400 before authentication; the
    // handler re-checks admin for every non-empty body.
    (
        Verb::Patch,
        Pattern::Exact("/access/api/v1/config"),
        "ACCESS-114",
    ),
];

/// Whether a request without credentials may reach `method path` through
/// one of the wave's entries. `path` has its trailing `/` trimmed already.
pub fn may_reach(method: &Method, path: &str) -> bool {
    let Some(verb) = verb_of(method) else {
        return false;
    };
    ENTRIES
        .iter()
        .any(|(v, pattern, _)| *v == verb && matches(*pattern, path))
}

fn verb_of(method: &Method) -> Option<Verb> {
    match *method {
        Method::GET | Method::HEAD => Some(Verb::Read),
        Method::POST => Some(Verb::Post),
        Method::PATCH => Some(Verb::Patch),
        _ => None,
    }
}

fn matches(pattern: Pattern, path: &str) -> bool {
    match pattern {
        Pattern::Exact(p) => path == p,
        Pattern::Under(prefix) => path
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(clean_tail),
    }
}

/// One or more segments, none empty, `.`, `..` or percent-encoded: a
/// wildcard entry must never stand in for a path the router would resolve
/// elsewhere.
fn clean_tail(tail: &str) -> bool {
    !tail.is_empty()
        && tail
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != ".." && !s.contains('%'))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    /// Every listed pair, pinned. A new entry must be added here too.
    #[test]
    fn every_listed_pair_is_reachable() {
        let pinned: &[(Method, &str)] = &[
            (Method::GET, "/artifactory/api/v1/system/liveness"),
            (Method::GET, "/artifactory/api/v1/system/readiness"),
            (Method::GET, "/artifactory/api/system/service_id"),
            (Method::GET, "/router/api/v1/system/health"),
            (Method::HEAD, "/router/api/v1/system/health"),
            (Method::GET, "/access/api/v1/system/ping"),
            (Method::GET, "/access/api/v1/system/liveness"),
            (Method::GET, "/access/api/v1/system/readiness"),
            (Method::GET, "/access/api/v1/system/version"),
            (Method::GET, "/jfbus/system/health/liveness"),
            (Method::GET, "/jfbus/system/health/readiness"),
            (Method::GET, "/event/api/v1/system/ping"),
            (Method::GET, "/event/api/v1/system/liveness"),
            (Method::GET, "/event/api/v1/system/readiness"),
            (Method::GET, "/jfconnect/api/v1/system/liveness"),
            (Method::GET, "/jfconnect/api/v1/system/readiness"),
            (Method::GET, "/onemodel/api/v1/system/ping"),
            (Method::GET, "/onemodel/api/v1/system/liveness"),
            (Method::GET, "/onemodel/api/v1/system/readiness"),
            (Method::POST, "/access/api/v1/oidc/token"),
            (
                Method::GET,
                "/artifactory/api/system/gateway/openid/authorize",
            ),
            (Method::POST, "/artifactory/api/system/gateway/openid/token"),
            (Method::POST, "/ui/api/v1/ui/auth/login"),
            (Method::PATCH, "/access/api/v1/config"),
        ];
        for (m, p) in pinned {
            assert!(may_reach(m, p), "{m} {p}");
        }
        assert_eq!(ENTRIES.len(), 22, "a new entry needs a pinned pair");
    }

    #[test]
    fn methods_and_neighbours_stay_closed() {
        for (m, p) in [
            // Wrong method on a listed path.
            (Method::POST, "/router/api/v1/system/health"),
            (Method::DELETE, "/access/api/v1/system/version"),
            (Method::GET, "/access/api/v1/oidc/token"),
            (Method::GET, "/ui/api/v1/ui/auth/login"),
            (Method::PUT, "/access/api/v1/config"),
            (Method::GET, "/access/api/v1/config"),
            (Method::POST, "/access/api/v1/config"),
            (Method::OPTIONS, "/router/api/v1/system/health"),
            // Neighbours and prefixes of listed paths.
            (Method::GET, "/router/api/v1/system"),
            (Method::GET, "/router/api/v1/system/healthz"),
            (Method::GET, "/router/api/v1/system/health/x"),
            (Method::GET, "/jfbus/system/health"),
            (Method::GET, "/jfbus/api/v1/topics"),
            (Method::GET, "/event/api/v1/subscriptions"),
            (Method::GET, "/jfconnect/api/v1/entitlements"),
            (Method::GET, "/jfconnect/api/v1/system/jpd_id"),
            (Method::POST, "/onemodel/api/v1/graphql"),
            (Method::GET, "/onemodel/api/v1/system/pingx"),
            (Method::GET, "/artifactory/api/system/gateway/openid"),
            (Method::GET, "/artifactory/api/system/gateway/openidx/a"),
            (Method::POST, "/ui/api/v1/ui/auth/logout"),
            (
                Method::POST,
                "/artifactory/api/system/gateway/openid/auth/s",
            ),
            (
                Method::POST,
                "/artifactory/api/system/gateway/openid/token/x",
            ),
            (Method::PUT, "/artifactory/api/system/gateway/openid/token"),
            (Method::POST, "/artifactory/api/system/security/logout"),
            (Method::GET, "/ui/api/v1/ui/auth/screen/global"),
            (Method::GET, "/access/api/v1/config/security"),
            // Wildcard entries refuse traversal and encoded segments.
            (Method::GET, "/jfbus/system/health/../../api/v1/topics"),
            (Method::GET, "/jfbus/system/health/./x"),
            (Method::GET, "/jfbus/system/health//x"),
            (Method::GET, "/jfbus/system/health/%2e%2e/x"),
            (
                Method::GET,
                "/artifactory/api/system/gateway/openid/../../../repositories",
            ),
        ] {
            assert!(!may_reach(&m, p), "{m} {p}");
        }
    }

    /// The hook in `compat::auth::anonymous_may_reach` widens nothing the
    /// auth tests already pin: management APIs still need credentials.
    #[test]
    fn management_apis_still_need_credentials() {
        use crate::compat::auth::anonymous_may_reach;
        for (m, p) in [
            (Method::GET, "/artifactory/api/repositories"),
            (Method::PUT, "/artifactory/api/repositories/r"),
            (Method::GET, "/artifactory/api/security/users"),
            (Method::GET, "/artifactory/api/system/version"),
            (Method::GET, "/access/api/v1/tokens"),
            (Method::GET, "/access/api/v1/projects"),
            (Method::GET, "/access/api/v1/config"),
            (Method::GET, "/access/api/v2/users"),
            (Method::GET, "/access/api/v2/users/admin"),
            (Method::POST, "/access/api/v2/groups"),
            (Method::GET, "/access/api/v2/permissions"),
            (Method::GET, "/access/api/v2/stages"),
            (Method::GET, "/event/api/v1/subscriptions"),
            (Method::GET, "/router/api/v1/topology/health"),
            (Method::GET, "/pfed/api/v1/federation/status"),
            (Method::GET, "/mc/api/v1/jpds"),
            (Method::GET, "/ui/api/v1/ui/auth/current"),
        ] {
            assert!(!anonymous_may_reach(&m, p), "{m} {p}");
        }
        // Trailing slashes are trimmed before the table is consulted.
        assert!(anonymous_may_reach(
            &Method::GET,
            "/router/api/v1/system/health/"
        ));
    }
}
