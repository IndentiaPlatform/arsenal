//! Release bundle v2 scans over HTTP (plan task 5.5; REQ-XRAY-DATA-026).
//!
//! - `GET /xray/api/v1/details/release_bundle_v2/<name>/<version>?operation=promotion|distribution`
//!   answers `200 {"name","version","operation","status"}`, `status` being
//!   `blocked` when a covering watch has a violation whose rule blocks that
//!   operation, `pending` while the bundle's content is still being scanned
//!   and `allowed` otherwise. Without a valid `operation` it answers the
//!   original's `400`.
//! - `POST /xray/api/v1/release_bundle_v2/status` `{"name","version"}`: the
//!   artifact status shape with `component_id:
//!   release-bundle-v2://<name>:<version>`.
//!
//! Like a build, a bundle is not scanned on its own: its content is the set
//! of scanned artifacts of indexed repositories its files name by sha256
//! (`compat_lc_bundle_artifacts`), so no table is added.

use arsenal_store::StorePool;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{SecondsFormat, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::auth::CompatUser;
use crate::compat::error::XrayError;
use crate::compat::scan::build;
use crate::compat::scan::evaluate::{self, ActiveWatch, Violation};
use crate::compat::scan::state::{self, Status};
use crate::compat::xray::builds::{members_content, members_status, violations_of, MANDATORY};
use crate::compat::xray::graph::field;
use crate::compat::xray::index_lists::bundle_indexed;
use crate::compat::xray::scan_graph::query_pairs;
use crate::compat::xray::summary::internal;
use crate::compat::xray::wire::{parse_object, BodyError};

/// The `400` of a details request without a valid `operation`.
pub const MISSING_OPERATION: &str =
    "Request payload is invalid as missing one of parameters parameter";

/// The repository release bundles v2 live in when no project names one.
const DEFAULT_REPO: &str = "release-bundles-v2";

type XResult<T> = Result<T, XrayError>;

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            "/xray/api/v1/details/release_bundle_v2/{name}/{version}",
            get(details),
        )
        .route("/xray/api/v1/release_bundle_v2/status", post(status))
}

// ---------------------------------------------------------------------------
// Pure parts
// ---------------------------------------------------------------------------

/// An operation a release bundle can be gated on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Promotion,
    Distribution,
}

impl Operation {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "promotion" => Some(Self::Promotion),
            "distribution" => Some(Self::Distribution),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Promotion => "promotion",
            Self::Distribution => "distribution",
        }
    }

    /// The boolean and object forms of the rule action that blocks it.
    fn actions(self) -> (&'static str, &'static str) {
        match self {
            Self::Promotion => ("block_release_bundle_promotion", "block_promotion"),
            Self::Distribution => ("block_release_bundle_distribution", "block_distribution"),
        }
    }
}

/// `release-bundle-v2://<name>:<version>`.
pub fn component_id(name: &str, version: &str) -> String {
    format!("release-bundle-v2://{name}:{version}")
}

/// Whether a watch's resources cover release bundle v2 `name`: an
/// `all-releaseBundlesV2` entry or a `releaseBundleV2` entry naming it.
pub fn covers_bundle(resources: &Value, name: &str) -> bool {
    resources.as_array().is_some_and(|list| {
        list.iter()
            .any(|r| match r.get("type").and_then(Value::as_str) {
                Some("all-releaseBundlesV2") => true,
                Some("releaseBundleV2") => r.get("name").and_then(Value::as_str) == Some(name),
                _ => false,
            })
    })
}

/// Whether a rule's actions block `op` (the boolean form, or the object
/// form with `active: true`).
pub fn rule_blocks(actions: &Value, op: Operation) -> bool {
    let (flag, object) = op.actions();
    actions.get(flag).and_then(Value::as_bool) == Some(true)
        || actions
            .pointer(&format!("/{object}/active"))
            .and_then(Value::as_bool)
            == Some(true)
}

/// Whether a not-ignored violation was raised by a rule that blocks `op`.
pub fn blocked(violations: &[Violation], watches: &[ActiveWatch], op: Operation) -> bool {
    violations
        .iter()
        .filter(|v| v.ignore_rule_id.is_none())
        .any(|v| {
            watches
                .iter()
                .flat_map(|w| &w.policies)
                .filter(|p| p.id == v.policy_id)
                .flat_map(|p| p.rules.as_array().into_iter().flatten())
                .filter(|r| r.get("name").and_then(Value::as_str) == Some(v.rule_name.as_str()))
                .any(|r| r.get("actions").is_some_and(|a| rule_blocks(a, op)))
        })
}

/// The `status` of a details answer.
pub fn gate_status(sca: Status, is_blocked: bool) -> &'static str {
    if is_blocked {
        "blocked"
    } else if sca.is_final() || sca == Status::NotScanned {
        "allowed"
    } else {
        "pending"
    }
}

/// The `release_bundle_v2/status` document: the artifact status shape.
pub fn status_doc(name: &str, version: &str, sca: Status, covered: bool) -> Value {
    let time = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let violations = match (covered, sca) {
        (false, _) => Status::NotScanned,
        (true, s) if s.is_final() => Status::Done,
        (true, _) => Status::Pending,
    };
    json!({
        "component_id": component_id(name, version),
        "overall": { "status": state::overall(covered, sca, violations).as_str(), "time": time },
        "details": {
            "sca": { "status": sca.as_str(), "time": time },
            "contextual_analysis": { "status": Status::NotSupported.as_str(), "time": time },
            "exposures": { "status": Status::NotScanned.as_str(), "time": time },
            "violations": { "status": violations.as_str(), "time": time },
        },
    })
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// A live bundle version: its id and repository (the default repository
/// first, then the newest).
async fn find(
    db: &StorePool,
    name: &str,
    version: &str,
) -> arsenal_store::Result<Option<(Uuid, String)>> {
    arsenal_store::query_as(
        "SELECT id, repository_key FROM compat_lc_bundles \
         WHERE name = $1 AND version = $2 AND deleted_at IS NULL \
         ORDER BY (repository_key = $3) DESC, created_millis DESC LIMIT 1",
    )
    .bind(name)
    .bind(version)
    .bind(DEFAULT_REPO)
    .fetch_optional(db)
    .await
}

/// The distinct lowercased sha256 checksums of a bundle's files, in order.
async fn checksums(db: &StorePool, bundle: Uuid) -> arsenal_store::Result<Vec<String>> {
    let rows: Vec<(String,)> = arsenal_store::query_as(
        "SELECT lower(sha256) FROM compat_lc_bundle_artifacts \
         WHERE bundle_id = $1 ORDER BY position, source_path",
    )
    .bind(bundle)
    .fetch_all(db)
    .await?;
    let mut out: Vec<String> = Vec::new();
    for (s,) in rows {
        if s.len() == 64 && !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

fn respond(r: XResult<Response>) -> Response {
    r.unwrap_or_else(IntoResponse::into_response)
}

fn bad(msg: &str) -> XrayError {
    XrayError::new(StatusCode::BAD_REQUEST, msg)
}

fn not_found(name: &str, version: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("Release bundle {name} version {version} doesn't exist or isn't indexed in Xray"),
    )
}

/// A bundle version's scan state: its members, their combined SCA status
/// (`NOT_SCANNED` off the indexing list) and the watches covering it.
struct Scanned {
    members: Vec<crate::compat::xray::summary::Located>,
    sca: Status,
    watches: Vec<ActiveWatch>,
}

async fn scanned(state: &SharedState, name: &str, version: &str) -> XResult<Scanned> {
    let (id, repo) = find(&state.db, name, version)
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found(name, version))?;
    let sums = checksums(&state.db, id).await.map_err(internal)?;
    let members = build::members(&state.db, &sums).await.map_err(internal)?;
    let indexed = bundle_indexed(&state.db, &repo, name)
        .await
        .map_err(internal)?;
    let sca = if indexed {
        members_status(state, &members).await?
    } else {
        Status::NotScanned
    };
    let watches = evaluate::active_watches(&state.db)
        .await
        .map_err(internal)?
        .into_iter()
        .filter(|w| covers_bundle(&w.watch.resources, name))
        .collect();
    Ok(Scanned {
        members,
        sca,
        watches,
    })
}

async fn details(
    State(state): State<SharedState>,
    CompatUser(auth): CompatUser,
    Path((name, version)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> Response {
    respond(
        async {
            let op = query_pairs(query.as_deref())
                .into_iter()
                .find(|(k, _)| k == "operation")
                .and_then(|(_, v)| Operation::parse(&v))
                .ok_or_else(|| bad(MISSING_OPERATION))?;
            let s = scanned(&state, &name, &version).await?;
            let is_blocked = if s.sca == Status::Done && !s.watches.is_empty() {
                let c = members_content(&state, &auth, &s.members).await?;
                let found = violations_of(&state, &c, &s.watches).await?;
                blocked(&found, &s.watches, op)
            } else {
                false
            };
            Ok(Json(json!({
                "name": name,
                "version": version,
                "operation": op.as_str(),
                "status": gate_status(s.sca, is_blocked),
            }))
            .into_response())
        }
        .await,
    )
}

async fn status(
    State(state): State<SharedState>,
    CompatUser(_auth): CompatUser,
    body: Bytes,
) -> Response {
    respond(
        async {
            let body = parse_object(&body, BodyError::Request)?;
            let (name, version) = (field(&body, "name"), field(&body, "version"));
            if name.is_empty() || version.is_empty() {
                return Err(bad(MANDATORY));
            }
            let s = scanned(&state, name, version).await?;
            Ok(Json(status_doc(name, version, s.sca, !s.watches.is_empty())).into_response())
        }
        .await,
    )
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::scan::evaluate::{Kind, WatchRef};
    use crate::compat::xray::policy_model::Policy;

    fn policy(id: Uuid, actions: Value) -> Policy {
        Policy {
            id,
            name: "p".into(),
            project_key: None,
            policy_type: "security".into(),
            description: None,
            rules: json!([{"name":"r1","priority":1,"criteria":{},"actions":actions}]),
            author: "admin".into(),
            created_at: Utc::now(),
            modified_at: Utc::now(),
        }
    }

    fn violation(policy_id: Uuid, rule: &str, ignored: bool) -> Violation {
        Violation {
            watch_id: Uuid::nil(),
            policy_id,
            rule_name: rule.into(),
            kind: Kind::Security,
            issue_id: "XRAY-1".into(),
            components: vec![],
            severity: "High".into(),
            is_blocking: false,
            fail_build: false,
            ignore_rule_id: ignored.then(Uuid::nil),
        }
    }

    fn watch(policies: Vec<Policy>) -> ActiveWatch {
        ActiveWatch {
            watch: WatchRef {
                id: Uuid::nil(),
                name: "w".into(),
                resources: json!([{"type":"all-releaseBundlesV2"}]),
            },
            policies,
        }
    }

    #[test]
    fn operations_parse() {
        assert_eq!(Operation::parse("promotion"), Some(Operation::Promotion));
        assert_eq!(
            Operation::parse(" Distribution "),
            Some(Operation::Distribution)
        );
        assert_eq!(Operation::parse(""), None);
        assert_eq!(Operation::parse("deploy"), None);
        assert_eq!(Operation::Distribution.as_str(), "distribution");
    }

    #[test]
    fn bundle_coverage() {
        assert!(covers_bundle(
            &json!([{"type":"all-releaseBundlesV2"}]),
            "x"
        ));
        assert!(covers_bundle(
            &json!([{"type":"build","name":"x"},{"type":"releaseBundleV2","name":"x"}]),
            "x"
        ));
        assert!(!covers_bundle(
            &json!([{"type":"releaseBundleV2","name":"y"}]),
            "x"
        ));
        assert!(!covers_bundle(&json!([{"type":"all-releaseBundles"}]), "x"));
        assert!(!covers_bundle(&json!({}), "x"));
    }

    #[test]
    fn rule_actions_block_their_operation() {
        let p = Operation::Promotion;
        let d = Operation::Distribution;
        assert!(rule_blocks(
            &json!({"block_release_bundle_promotion":true}),
            p
        ));
        assert!(!rule_blocks(
            &json!({"block_release_bundle_promotion":true}),
            d
        ));
        assert!(rule_blocks(
            &json!({"block_distribution":{"active":true}}),
            d
        ));
        assert!(!rule_blocks(
            &json!({"block_distribution":{"active":false}}),
            d
        ));
        assert!(!rule_blocks(&json!({}), p));
    }

    #[test]
    fn violations_block_through_their_rule() {
        let id = Uuid::new_v4();
        let ws = vec![watch(vec![policy(
            id,
            json!({"block_release_bundle_promotion":true}),
        )])];
        let op = Operation::Promotion;
        assert!(blocked(&[violation(id, "r1", false)], &ws, op));
        assert!(!blocked(&[violation(id, "r1", true)], &ws, op));
        assert!(!blocked(&[violation(id, "r2", false)], &ws, op));
        assert!(!blocked(&[violation(Uuid::new_v4(), "r1", false)], &ws, op));
        assert!(!blocked(
            &[violation(id, "r1", false)],
            &ws,
            Operation::Distribution
        ));
        assert!(!blocked(&[], &ws, op));
    }

    #[test]
    fn gate_statuses() {
        assert_eq!(gate_status(Status::Done, true), "blocked");
        assert_eq!(gate_status(Status::Done, false), "allowed");
        assert_eq!(gate_status(Status::NotScanned, false), "allowed");
        assert_eq!(gate_status(Status::Scanning, false), "pending");
        assert_eq!(gate_status(Status::Pending, false), "pending");
    }

    #[test]
    fn status_doc_names_the_bundle() {
        let d = status_doc("rb", "1.0.0", Status::Done, false);
        assert_eq!(d["component_id"], "release-bundle-v2://rb:1.0.0");
        assert_eq!(d["overall"]["status"], "DONE");
        assert_eq!(d["details"]["sca"]["status"], "DONE");
        assert_eq!(d["details"]["violations"]["status"], "NOT_SCANNED");
        let d = status_doc("rb", "1", Status::Scanning, true);
        assert_eq!(d["details"]["violations"]["status"], "PENDING");
    }
}
