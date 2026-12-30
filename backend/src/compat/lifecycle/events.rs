//! Event subscriptions, `/event/api/v1/subscriptions` (task 7.1,
//! REQ-LIFECYCLE-051, 056).
//!
//! - `POST /subscriptions` (admin) validates the document against the
//!   [`DOMAINS`] registry and stores it as given; the answer is `201` with
//!   the stored document (`enabled` defaulted to `true`).
//! - `GET /subscriptions/<key>` answers it, `DELETE` removes it (`404` when
//!   unknown).
//! - The registry holds the lifecycle domains only; a later platform wave
//!   adds its domains by extending [`DOMAINS`] (REQ-PLATFORM-006).
//! - Delivery is not implemented: the promotion and bundle-creation paths
//!   would look subscriptions up through [`store::matching`]-style queries on
//!   `compat_lc_event_subscriptions` (REQ-LIFECYCLE-058, UNVALIDATED).

use arsenal_store::StorePool;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{Map, Value};

use super::error::EvidenceError;
use crate::api::SharedState;
use crate::compat::auth::CompatAdmin;

/// Prefix of the event API.
pub const PREFIX: &str = "/event/api/v1";

/// How a domain's `criteria` are checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Criteria {
    /// Taken as given.
    Any,
    /// `anyReleaseBundle:true` or a non-empty `selectedReleaseBundles`
    /// object map, unless the subscription is disabled.
    ReleaseBundles,
}

/// One subscribable event domain.
#[derive(Debug, Clone, Copy)]
pub struct Domain {
    pub id: &'static str,
    pub event_types: &'static [&'static str],
    pub criteria: Criteria,
}

/// The domains this module serves.
pub const DOMAINS: &[Domain] = &[
    Domain {
        id: "release_bundle_v2_promotion",
        event_types: &[
            "release_bundle_v2_promotion_started",
            "release_bundle_v2_promotion_completed",
            "release_bundle_v2_promotion_failed",
        ],
        criteria: Criteria::Any,
    },
    Domain {
        id: "release_bundle_v2",
        event_types: &[
            "release_bundle_v2_started",
            "release_bundle_v2_completed",
            "release_bundle_v2_failed",
        ],
        criteria: Criteria::ReleaseBundles,
    },
    Domain {
        id: "build",
        event_types: &["promoted"],
        criteria: Criteria::Any,
    },
    Domain {
        id: "docker",
        event_types: &["promoted"],
        criteria: Criteria::Any,
    },
];

pub fn domain(id: &str) -> Option<&'static Domain> {
    DOMAINS.iter().find(|d| d.id == id)
}

/// A validated subscription, ready to store.
#[derive(Debug, Clone, PartialEq)]
pub struct Subscription {
    pub key: String,
    pub domain: String,
    pub event_types: Vec<String>,
    pub criteria: Value,
    pub project_key: Option<String>,
    pub enabled: bool,
    pub url: Option<String>,
    pub document: Value,
}

fn bad(message: impl Into<String>) -> EvidenceError {
    EvidenceError::bad_request(message)
}

fn release_bundle_criteria(criteria: &Value) -> Result<bool, EvidenceError> {
    let any = criteria
        .get("anyReleaseBundle")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let selected = match criteria.get("selectedReleaseBundles") {
        None | Some(Value::Null) => false,
        Some(Value::Object(m)) => {
            if m.values().any(|v| !v.is_array()) {
                return Err(bad(
                    "selectedReleaseBundles values must be lists of repository keys",
                ));
            }
            !m.is_empty()
        }
        Some(_) => return Err(bad("selectedReleaseBundles must be an object")),
    };
    Ok(any || selected)
}

/// Validate a POSTed subscription document (everything but the project
/// lookup, which needs the database).
pub fn parse(body: &[u8]) -> Result<Subscription, EvidenceError> {
    let mut doc: Map<String, Value> = match serde_json::from_slice(body) {
        Ok(Value::Object(m)) => m,
        _ => return Err(bad("Invalid subscription body")),
    };
    let key = doc
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| bad("key cannot be empty"))?
        .to_string();
    if key.len() > 255 || key.contains('/') {
        return Err(bad(format!("invalid subscription key '{key}'")));
    }
    let enabled = match doc.get("enabled") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad("enabled must be a boolean")),
    };
    doc.insert("enabled".into(), Value::Bool(enabled));
    let filter = doc
        .get("event_filter")
        .and_then(Value::as_object)
        .ok_or_else(|| bad("event_filter cannot be empty"))?;
    let domain_id = filter
        .get("domain")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("event_filter.domain cannot be empty"))?;
    let dom = domain(domain_id)
        .ok_or_else(|| bad(format!("domain with id '{domain_id}' was not found")))?;
    let event_types: Vec<String> = match filter.get("event_types") {
        Some(Value::Array(a)) if !a.is_empty() => a
            .iter()
            .map(|t| t.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or_else(|| bad("event_types must be strings"))?,
        _ => return Err(bad("event_types cannot be empty")),
    };
    if let Some(t) = event_types
        .iter()
        .find(|t| !dom.event_types.contains(&t.as_str()))
    {
        return Err(bad(format!(
            "event type '{t}' isn't supported by the domain '{}'",
            dom.id
        )));
    }
    let criteria = filter
        .get("criteria")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    if !criteria.is_object() {
        return Err(bad("criteria must be an object"));
    }
    if dom.criteria == Criteria::ReleaseBundles && !release_bundle_criteria(&criteria)? && enabled {
        return Err(bad("bundles criteria cannot be empty"));
    }
    let project_key = match doc.get("project_key") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) if p.is_empty() => None,
        Some(Value::String(p)) => Some(p.clone()),
        Some(_) => return Err(bad("project_key must be a string")),
    };
    let url = doc
        .get("handlers")
        .and_then(Value::as_array)
        .and_then(|h| h.iter().find_map(|h| h.get("url")?.as_str()))
        .map(str::to_string);
    Ok(Subscription {
        key,
        domain: dom.id.to_string(),
        event_types,
        criteria,
        project_key,
        enabled,
        url,
        document: Value::Object(doc),
    })
}

pub mod store {
    use super::*;

    fn db_err(e: arsenal_store::Error) -> EvidenceError {
        tracing::error!("compat event subscriptions: {e}");
        EvidenceError::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
    }

    pub async fn project_exists(db: &StorePool, key: &str) -> Result<bool, EvidenceError> {
        arsenal_store::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE key = $1)",
        )
        .bind(key)
        .fetch_one(db)
        .await
        .map_err(db_err)
    }

    /// Insert; `false` when the key is taken.
    pub async fn insert(
        db: &StorePool,
        s: &Subscription,
        created_by: &str,
    ) -> Result<bool, EvidenceError> {
        let r = arsenal_store::query(
            "INSERT INTO compat_lc_event_subscriptions \
             (key, domain, event_types, criteria, project_key, enabled, url, document, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT (key) DO NOTHING",
        )
        .bind(&s.key)
        .bind(&s.domain)
        .bind(&s.event_types)
        .bind(&s.criteria)
        .bind(&s.project_key)
        .bind(s.enabled)
        .bind(&s.url)
        .bind(&s.document)
        .bind(created_by)
        .execute(db)
        .await
        .map_err(db_err)?;
        Ok(r.rows_affected() == 1)
    }

    pub async fn document(db: &StorePool, key: &str) -> Result<Option<Value>, EvidenceError> {
        arsenal_store::query_scalar::<_, Value>(
            "SELECT document FROM compat_lc_event_subscriptions WHERE key = $1",
        )
        .bind(key)
        .fetch_optional(db)
        .await
        .map_err(db_err)
    }

    pub async fn delete(db: &StorePool, key: &str) -> Result<bool, EvidenceError> {
        let r = arsenal_store::query("DELETE FROM compat_lc_event_subscriptions WHERE key = $1")
            .bind(key)
            .execute(db)
            .await
            .map_err(db_err)?;
        Ok(r.rows_affected() == 1)
    }

    /// The enabled subscriptions of a domain listening for `event_type`:
    /// the lookup the (future) delivery hook uses.
    pub async fn matching(
        db: &StorePool,
        domain: &str,
        event_type: &str,
    ) -> Result<Vec<Value>, EvidenceError> {
        arsenal_store::query_scalar::<_, Value>(
            "SELECT document FROM compat_lc_event_subscriptions \
             WHERE enabled AND domain = $1 AND $2 = ANY(event_types) ORDER BY key",
        )
        .bind(domain)
        .bind(event_type)
        .fetch_all(db)
        .await
        .map_err(db_err)
    }
}

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(&format!("{PREFIX}/subscriptions"), post(create))
        .route(
            &format!("{PREFIX}/subscriptions/{{key}}"),
            get(read).delete(remove),
        )
}

type Answer = Result<Response, EvidenceError>;

fn not_found(key: &str) -> EvidenceError {
    EvidenceError::not_found(format!("subscription with key '{key}' was not found"))
}

async fn create(
    State(state): State<SharedState>,
    CompatAdmin(user): CompatAdmin,
    body: axum::body::Bytes,
) -> Answer {
    let sub = parse(&body)?;
    if let Some(p) = &sub.project_key {
        if !store::project_exists(&state.db, p).await? {
            return Err(bad(format!("project {p} does not exist")));
        }
    }
    if !store::insert(&state.db, &sub, &user.username).await? {
        return Err(EvidenceError::new(
            StatusCode::CONFLICT,
            format!("subscription with key '{}' already exists", sub.key),
        ));
    }
    Ok((StatusCode::CREATED, Json(sub.document)).into_response())
}

async fn read(
    State(state): State<SharedState>,
    CompatAdmin(_user): CompatAdmin,
    Path(key): Path<String>,
) -> Answer {
    let doc = store::document(&state.db, &key)
        .await?
        .ok_or_else(|| not_found(&key))?;
    Ok(Json(doc).into_response())
}

async fn remove(
    State(state): State<SharedState>,
    CompatAdmin(_user): CompatAdmin,
    Path(key): Path<String>,
) -> Answer {
    if store::delete(&state.db, &key).await? {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(not_found(&key))
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sub(domain: &str, types: Value, criteria: Value, extra: Value) -> Value {
        let mut v = json!({
            "key": "k1",
            "enabled": true,
            "event_filter": {"domain": domain, "event_types": types, "criteria": criteria},
            "handlers": [{"handler_type": "webhook", "url": "https://example.com/h"}],
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    fn run(v: Value) -> Result<Subscription, EvidenceError> {
        parse(v.to_string().as_bytes())
    }

    fn msg(v: Value) -> String {
        run(v).unwrap_err().message
    }

    #[test]
    fn promotion_domain_is_stored_as_given() {
        let types = json!([
            "release_bundle_v2_promotion_started",
            "release_bundle_v2_promotion_completed",
            "release_bundle_v2_promotion_failed"
        ]);
        let v = sub(
            "release_bundle_v2_promotion",
            types.clone(),
            json!({"selectedEnvironments": ["PROD"]}),
            json!({}),
        );
        let s = run(v.clone()).unwrap();
        assert_eq!(s.key, "k1");
        assert_eq!(s.domain, "release_bundle_v2_promotion");
        assert_eq!(s.event_types.len(), 3);
        assert_eq!(s.url.as_deref(), Some("https://example.com/h"));
        assert!(s.enabled);
        assert_eq!(s.document, v);
        assert_eq!(s.document["event_filter"]["event_types"], types);
    }

    #[test]
    fn foreign_event_type_and_unknown_domain_are_400() {
        let m = msg(sub(
            "release_bundle_v2_promotion",
            json!(["release_bundle_v2_promotion_bogus"]),
            json!({}),
            json!({}),
        ));
        assert!(m.contains("isn't supported by the domain"), "{m}");
        let m = msg(sub(
            "artifact_lifecycle",
            json!(["archive"]),
            json!({}),
            json!({}),
        ));
        assert_eq!(m, "domain with id 'artifact_lifecycle' was not found");
    }

    #[test]
    fn build_and_docker_promoted() {
        for d in ["build", "docker"] {
            let s = run(sub(
                d,
                json!(["promoted"]),
                json!({"anyBuild": true}),
                json!({}),
            ))
            .unwrap();
            assert_eq!(s.event_types, vec!["promoted".to_string()]);
        }
        assert!(run(sub("build", json!(["deployed"]), json!({}), json!({}))).is_err());
    }

    #[test]
    fn release_bundle_criteria_rules() {
        let t = json!(["release_bundle_v2_completed"]);
        assert!(run(sub(
            "release_bundle_v2",
            t.clone(),
            json!({"anyReleaseBundle": true, "selectedReleaseBundles": {}}),
            json!({}),
        ))
        .is_ok());
        let s = run(sub(
            "release_bundle_v2",
            t.clone(),
            json!({"anyReleaseBundle": false, "selectedReleaseBundles": {"rb": ["release-bundles-v2"]}}),
            json!({"enabled": false}),
        ))
        .unwrap();
        assert_eq!(
            s.document["event_filter"]["criteria"]["selectedReleaseBundles"]["rb"][0],
            "release-bundles-v2"
        );
        assert_eq!(
            msg(sub("release_bundle_v2", t.clone(), json!({}), json!({}))),
            "bundles criteria cannot be empty"
        );
        let s = run(sub(
            "release_bundle_v2",
            t.clone(),
            json!({}),
            json!({"enabled": false}),
        ))
        .unwrap();
        assert!(!s.enabled);
        assert_eq!(s.document["enabled"], false);
        assert!(run(sub(
            "release_bundle_v2",
            t.clone(),
            json!({"selectedReleaseBundles": ["rb"]}),
            json!({}),
        ))
        .is_err());
        assert!(run(sub(
            "release_bundle_v2",
            t,
            json!({"selectedReleaseBundles": {"rb": "x"}}),
            json!({}),
        ))
        .is_err());
    }

    #[test]
    fn shape_errors() {
        assert!(parse(b"not json").is_err());
        assert!(parse(b"[]").is_err());
        let mut v = sub("build", json!(["promoted"]), json!({}), json!({}));
        v["key"] = json!("");
        assert_eq!(msg(v), "key cannot be empty");
        let mut v = sub("build", json!(["promoted"]), json!({}), json!({}));
        v["key"] = json!("a/b");
        assert!(run(v).is_err());
        let mut v = sub("build", json!(["promoted"]), json!({}), json!({}));
        v["enabled"] = json!("yes");
        assert!(run(v).is_err());
        let mut v = sub("build", json!(["promoted"]), json!({}), json!({}));
        v.as_object_mut().unwrap().remove("event_filter");
        assert!(run(v).is_err());
        assert!(run(sub("build", json!([]), json!({}), json!({}))).is_err());
        assert!(run(sub("build", json!([1]), json!({}), json!({}))).is_err());
        assert!(run(sub("build", json!(["promoted"]), json!([]), json!({}))).is_err());
        let mut v = sub("build", json!(["promoted"]), json!({}), json!({}));
        v["event_filter"].as_object_mut().unwrap().remove("domain");
        assert!(run(v).is_err());
        assert!(run(sub(
            "build",
            json!(["promoted"]),
            json!({}),
            json!({"project_key": 5})
        ))
        .is_err());
    }

    #[test]
    fn defaults_and_project_key() {
        let mut v = sub(
            "build",
            json!(["promoted"]),
            json!({}),
            json!({"project_key": "p1"}),
        );
        v.as_object_mut().unwrap().remove("enabled");
        v["event_filter"]
            .as_object_mut()
            .unwrap()
            .remove("criteria");
        let s = run(v).unwrap();
        assert!(s.enabled);
        assert_eq!(s.document["enabled"], true);
        assert_eq!(s.criteria, json!({}));
        assert_eq!(s.project_key.as_deref(), Some("p1"));
        let s = run(sub(
            "build",
            json!(["promoted"]),
            json!({}),
            json!({"project_key": ""}),
        ))
        .unwrap();
        assert_eq!(s.project_key, None);
    }

    #[test]
    fn registry_lookup() {
        assert_eq!(domain("docker").unwrap().event_types, &["promoted"]);
        assert!(domain("nope").is_none());
        assert_eq!(not_found("x").status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn routes_build() {
        let _ = routes();
    }
}
