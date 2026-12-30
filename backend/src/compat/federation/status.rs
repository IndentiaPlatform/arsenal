//! Federation status views of one JPD (plan 11.5; REQ-FEDERATION-013, 014,
//! 028, 042).
//!
//! This deployment runs no federation engine that syncs with peers, but it
//! answers as the original does with its federation service ("RTFS") on:
//!
//! - `GET api/federation/rtfs`: bare `true` (`text/plain`).
//! - `GET ui/federation/status/{stateSummary,stateList,connectionStates/<k>}`
//!   and `GET ui/federation/monitor` (admin): the counters and lists are built
//!   from the stored member lists ([`super::members`]). Only members on
//!   another JPD are connections; since nothing ever syncs with them, an
//!   enabled one is `NOT_AVAILABLE` and a disabled one `DISABLED`. A
//!   federated repository with only its own member (or a plain repository)
//!   has no connections, as on the original.
//! - `GET api/v2/federation/status/repo/<k>[/<fk>]`: the legacy v2 routes,
//!   `405` with the original's text while RTFS is on.
//! - `GET api/federation/validate/<k>`: a user call carries no peer clock
//!   information, so `400` "...Time is not synced between federated members."
//!   for any key.
//! - `GET api/federation/property/<k>/<file>`: no artifact here has a
//!   federation event id, so the lookup is always refused (`400`; the
//!   original answers `500`, the requirement only names the message).

use axum::{
    extract::{OriginalUri, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Map, Value};

use crate::api::SharedState;
use crate::compat::auth::{CompatAdmin, CompatUser};
use crate::compat::error::ArtifactoryError;
use crate::compat::repos::handlers::artifactory_base;

use super::members::{self, Member};

const UI: &str = "/artifactory/ui/federation";
const API: &str = "/artifactory/api/federation";
const V2: &str = "/artifactory/api/v2/federation/status/repo";

/// The state counters of `stateSummary`, in the original's order.
pub const STATES: [&str; 8] = [
    "HEALTHY",
    "READ_ONLY",
    "NOT_AVAILABLE",
    "DELAYED",
    "PENDING_FS",
    "FULL_SYNC_RUNNING",
    "ERROR",
    "DISABLED",
];

pub const V2_REPO: &str = "RTFS is enabled therefore get repo status is not allowed";
pub const V2_FEDERATED: &str =
    "RTFS is enabled therefore get federated repo status by federated key is not allowed";
pub const NOT_SYNCED: &str =
    "Validation of federated repository failed: Time is not synced between federated members.";

/// The routes of this module.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{API}/rtfs"), get(rtfs))
        .route(&format!("{UI}/status/stateSummary"), get(state_summary))
        .route(&format!("{UI}/status/stateList"), get(state_list))
        .route(
            &format!("{UI}/status/connectionStates/{{key}}"),
            get(connection_states),
        )
        .route(&format!("{UI}/monitor"), get(monitor))
        .route(&format!("{V2}/{{key}}"), get(v2_repo))
        .route(&format!("{V2}/{{key}}/{{fkey}}"), get(v2_federated))
        .route(&format!("{API}/validate/{{key}}"), get(validate))
        .route(&format!("{API}/property/{{key}}/{{*file}}"), get(property))
}

fn text(status: StatusCode, body: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain")],
        body.to_string(),
    )
        .into_response()
}

/// A federated repository with its stored members.
#[derive(Debug, Clone)]
pub struct Federation {
    pub key: String,
    pub members: Vec<Member>,
    pub priority: Value,
}

/// The status of a connection to `member`: nothing syncs with a peer here.
pub fn member_status(member: &Member) -> &'static str {
    if member.enabled {
        "NOT_AVAILABLE"
    } else {
        "DISABLED"
    }
}

/// The members of `fed` on another JPD (this instance's own member is no
/// connection).
pub fn peers<'a>(fed: &'a Federation, base: &'a str) -> impl Iterator<Item = &'a Member> {
    fed.members
        .iter()
        .filter(move |m| !members::is_self(&m.url, base, &fed.key))
}

/// `stateSummary`: one counter per state, over every peer connection.
pub fn summary(feds: &[Federation], base: &str) -> Value {
    let mut counts: Map<String, Value> = STATES.iter().map(|s| (s.to_string(), json!(0))).collect();
    for fed in feds {
        for m in peers(fed, base) {
            let c = counts.entry(member_status(m)).or_insert(json!(0));
            *c = json!(c.as_i64().unwrap_or(0) + 1);
        }
    }
    json!({ "federationStates": counts })
}

/// `stateList`: the federated repositories that have a peer.
pub fn state_list_doc(feds: &[Federation], base: &str) -> Value {
    let list: Vec<Value> = feds
        .iter()
        .filter_map(|fed| {
            let infos: Vec<Value> = peers(fed, base)
                .map(|m| {
                    json!({
                        "url": m.url,
                        "repoKey": remote_key(&m.url),
                        "aggregatedStatus": member_status(m),
                        "isInLag": false,
                        "isDisabled": !m.enabled,
                        "isSupported": true,
                    })
                })
                .collect();
            (!infos.is_empty()).then(|| {
                json!({
                    "localRepoKey": fed.key,
                    "memberInfoList": infos,
                    "priority": fed.priority,
                })
            })
        })
        .collect();
    json!({ "federations": list })
}

/// `connectionStates/<key>`: one entry per peer of `fed` (none for a
/// repository that is not federated).
pub fn connections_doc(fed: Option<&Federation>, base: &str) -> Value {
    let list: Vec<Value> = fed
        .map(|fed| {
            peers(fed, base)
                .map(|m| {
                    json!({
                        "localRepoKey": fed.key,
                        "localPlatformUrl": base.trim_end_matches("/artifactory"),
                        "remoteRepoKey": remote_key(&m.url),
                        "remotePlatformUrl": remote_platform(&m.url),
                        "status": member_status(m),
                        "lagInMs": 0,
                        "queuedEvents": 0,
                        "disabled": !m.enabled,
                        "supported": true,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "memberConnections": list })
}

/// The repository key of a member URL (`.../artifactory/<key>`).
pub fn remote_key(url: &str) -> String {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The platform URL of a member URL (the part before `/artifactory/<key>`).
pub fn remote_platform(url: &str) -> String {
    let url = url.trim_end_matches('/');
    let without_key = url.rsplit_once('/').map_or(url, |(head, _)| head);
    without_key
        .strip_suffix("/artifactory")
        .unwrap_or(without_key)
        .to_string()
}

/// A stored config row as a [`Federation`], or `None` when it is not one.
pub fn federation_of(key: String, config: &Value) -> Option<Federation> {
    let config = config.as_object()?;
    if !members::is_federated_config(config) {
        return None;
    }
    let members = members::parse_members(&config[members::MEMBERS_FIELD]).unwrap_or_default();
    let priority = config
        .get("priority")
        .cloned()
        .unwrap_or_else(|| json!("STANDARD"));
    Some(Federation {
        key,
        members,
        priority,
    })
}

async fn load(state: &SharedState, key: Option<&str>) -> Result<Vec<Federation>, ArtifactoryError> {
    let rows: Vec<(String, Value)> = arsenal_store::query_as(
        "SELECT r.key, c.config FROM compat_repo_config c \
         JOIN repositories r ON r.id = c.repository_id \
         WHERE jsonb_typeof(c.config -> 'members') = 'array' \
           AND ($1::text IS NULL OR r.key = $1) \
         ORDER BY r.key",
    )
    .bind(key)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "compat federation status failed");
        ArtifactoryError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
    })?;
    Ok(rows
        .into_iter()
        .filter_map(|(k, c)| federation_of(k, &c))
        .collect())
}

async fn rtfs(_u: CompatUser) -> Response {
    text(StatusCode::OK, "true")
}

async fn state_summary(
    _a: CompatAdmin,
    State(state): State<SharedState>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Result<Json<Value>, ArtifactoryError> {
    let feds = load(&state, None).await?;
    Ok(Json(summary(&feds, &artifactory_base(&headers, &uri))))
}

async fn state_list(
    _a: CompatAdmin,
    State(state): State<SharedState>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Result<Json<Value>, ArtifactoryError> {
    let feds = load(&state, None).await?;
    Ok(Json(state_list_doc(
        &feds,
        &artifactory_base(&headers, &uri),
    )))
}

async fn connection_states(
    _a: CompatAdmin,
    State(state): State<SharedState>,
    Path(key): Path<String>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Result<Json<Value>, ArtifactoryError> {
    let feds = load(&state, Some(&key)).await?;
    Ok(Json(connections_doc(
        feds.first(),
        &artifactory_base(&headers, &uri),
    )))
}

/// The monitor list: no federation event is ever pending here.
async fn monitor(_a: CompatAdmin) -> Json<Value> {
    Json(json!([]))
}

async fn v2_repo(_u: CompatUser, Path(_key): Path<String>) -> Response {
    text(StatusCode::METHOD_NOT_ALLOWED, V2_REPO)
}

async fn v2_federated(_u: CompatUser, Path(_keys): Path<(String, String)>) -> Response {
    text(StatusCode::METHOD_NOT_ALLOWED, V2_FEDERATED)
}

async fn validate(_u: CompatUser, Path(_key): Path<String>) -> Response {
    text(StatusCode::BAD_REQUEST, NOT_SYNCED)
}

/// The refusal of a property lookup without a federation event id.
pub fn property_refusal(key: &str, file: &str) -> String {
    format!(
        "Retrieval of properties for federated repo {key} of artifact {file} has failed: \
         no federation event id"
    )
}

async fn property(_u: CompatUser, Path((key, file)): Path<(String, String)>) -> ArtifactoryError {
    ArtifactoryError::bad_request(property_refusal(&key, file.trim_start_matches('/')))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "http://h/artifactory";

    fn fed(key: &str, members: &[(&str, bool)]) -> Federation {
        Federation {
            key: key.into(),
            members: members
                .iter()
                .map(|(u, e)| Member {
                    url: u.to_string(),
                    enabled: *e,
                })
                .collect(),
            priority: json!("STANDARD"),
        }
    }

    #[test]
    fn self_only_federation_has_no_connections() {
        let f = fed("a", &[("http://h/artifactory/a", true)]);
        let s = summary(std::slice::from_ref(&f), BASE);
        for st in STATES {
            assert_eq!(s["federationStates"][st], 0, "{st}");
        }
        assert_eq!(
            state_list_doc(std::slice::from_ref(&f), BASE)["federations"],
            json!([])
        );
        assert_eq!(
            connections_doc(Some(&f), BASE)["memberConnections"],
            json!([])
        );
        assert_eq!(
            connections_doc(None, BASE),
            json!({"memberConnections": []})
        );
    }

    #[test]
    fn peers_are_counted_and_listed() {
        let f = fed(
            "a",
            &[
                ("http://h/artifactory/a", true),
                ("https://o/artifactory/b", true),
                ("https://p/artifactory/c/", false),
            ],
        );
        let s = summary(std::slice::from_ref(&f), BASE);
        assert_eq!(s["federationStates"]["NOT_AVAILABLE"], 1);
        assert_eq!(s["federationStates"]["DISABLED"], 1);
        assert_eq!(s["federationStates"]["HEALTHY"], 0);
        let l = state_list_doc(std::slice::from_ref(&f), BASE);
        assert_eq!(l["federations"][0]["localRepoKey"], "a");
        assert_eq!(l["federations"][0]["memberInfoList"][1]["repoKey"], "c");
        assert_eq!(l["federations"][0]["memberInfoList"][1]["isDisabled"], true);
        let c = connections_doc(Some(&f), BASE);
        let c0 = &c["memberConnections"][0];
        assert_eq!(c0["remotePlatformUrl"], "https://o");
        assert_eq!(c0["remoteRepoKey"], "b");
        assert_eq!(c0["localPlatformUrl"], "http://h");
        assert_eq!(c0["status"], "NOT_AVAILABLE");
    }

    #[test]
    fn stored_configs() {
        let c = json!({"members": [{"url": "u", "enabled": true}], "priority": "HIGH"});
        let f = federation_of("k".into(), &c).unwrap();
        assert_eq!(f.members.len(), 1);
        assert_eq!(f.priority, "HIGH");
        assert!(federation_of("k".into(), &json!({})).is_none());
        assert!(federation_of("k".into(), &json!({"members": "x"})).is_none());
    }

    #[test]
    fn member_urls() {
        assert_eq!(
            remote_platform("https://o:8/x/artifactory/k"),
            "https://o:8/x"
        );
        assert_eq!(remote_platform("https://o/k"), "https://o");
        assert_eq!(remote_key("https://o/artifactory/k/"), "k");
    }

    #[test]
    fn property_message_has_the_original_prefix() {
        assert!(property_refusal("r", "d/a.txt").starts_with(
            "Retrieval of properties for federated repo r of artifact d/a.txt has failed"
        ));
    }

    #[tokio::test]
    async fn routes_build_alongside_the_fallbacks() {
        // Route conflicts panic at build time.
        let _ = super::super::routes();
    }
}
