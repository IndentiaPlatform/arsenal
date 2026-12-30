//! The event catalogue: `GET /event/api/v1/domains` (REQ-INTEGRATIONS-001).
//!
//! A static table of the domains and event types this platform emits, each
//! type with its flags (`require_admin`, `support_projects`) and a
//! `payload_sample`: the JSON text of the event's `data` object. The
//! subscription API validates `event_filter.domain`/`event_types` against
//! the same table ([`event_type`]).

use axum::{routing::get, Json, Router};
use serde_json::{json, Value};

use crate::compat::auth::CompatUser;
use crate::compat::bearer::BearerOnly;

/// One event type of a domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventType {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub require_admin: bool,
    pub support_projects: bool,
    /// JSON text of a sample `data` object.
    pub payload_sample: &'static str,
}

/// One domain of the catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Domain {
    pub id: &'static str,
    pub name: &'static str,
    /// The service emitting the domain's events (`artifactory`, `access`).
    pub service: &'static str,
    pub event_types: &'static [EventType],
}

#[cfg(test)]
const USER_CONTEXT: &str = r#""user_context":{"id":"admin","is_token":false,"realm":"internal"}"#;

/// Flags of the artifact family (`artifact`, `artifact_property`, `docker`).
const fn repo_event(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    payload_sample: &'static str,
) -> EventType {
    EventType {
        id,
        name,
        description,
        require_admin: false,
        support_projects: true,
        payload_sample,
    }
}

/// Flags of the build domain: project-scoped, admin only.
const fn build_event(id: &'static str, name: &'static str, description: &'static str) -> EventType {
    EventType {
        id,
        name,
        description,
        require_admin: true,
        support_projects: true,
        payload_sample: BUILD_SAMPLE,
    }
}

const ARTIFACT_SAMPLE: &str = concat!(
    r#"{"repo_key":"example-repo-local","path":"dir/file.bin","name":"file.bin","#,
    r#""sha256":"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b","#,
    r#""size":1024,"#,
    r#""user_context":{"id":"admin","is_token":false,"realm":"internal"}}"#
);

const ARTIFACT_MOVE_SAMPLE: &str = concat!(
    r#"{"repo_key":"example-repo-local","path":"dir/file.bin","name":"file.bin","#,
    r#""sha256":"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b","#,
    r#""size":1024,"source_repo_path":"example-repo-local/dir/file.bin","#,
    r#""target_repo_path":"other-repo-local/dir/file.bin","#,
    r#""user_context":{"id":"admin","is_token":false,"realm":"internal"}}"#
);

const PROPERTY_SAMPLE: &str = concat!(
    r#"{"repo_key":"example-repo-local","path":"dir/file.bin","name":"file.bin","#,
    r#""sha256":"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b","#,
    r#""size":1024,"property_key":"release","property_values":["1.0"],"#,
    r#""user_context":{"id":"admin","is_token":false,"realm":"internal"}}"#
);

const DOCKER_SAMPLE: &str = concat!(
    r#"{"repo_key":"docker-local","path":"alpine/3.20/manifest.json","name":"manifest.json","#,
    r#""sha256":"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b","#,
    r#""size":528,"image_name":"alpine","tag":"3.20","image_type":"docker","platforms":[],"#,
    r#""user_context":{"id":"admin","is_token":false,"realm":"internal"}}"#
);

const DOCKER_PROMOTE_SAMPLE: &str = concat!(
    r#"{"repo_key":"docker-local","path":"alpine/3.20/manifest.json","name":"manifest.json","#,
    r#""sha256":"6b86b273ff34fce19d6b804eff5a3f5747ada4eaa22f1d49c01e52ddb7875b4b","#,
    r#""size":528,"image_name":"alpine","tag":"3.20","image_type":"docker","platforms":[],"#,
    r#""target_repo":"docker-prod","target_tag":"3.20","#,
    r#""user_context":{"id":"admin","is_token":false,"realm":"internal"}}"#
);

const BUILD_SAMPLE: &str = concat!(
    r#"{"build_name":"example-build","build_number":"1","#,
    r#""build_started":"2026-01-01T00:00:00.000+0000"}"#
);

const RB_SAMPLE: &str = concat!(
    r#"{"release_bundle_name":"example-bundle","release_bundle_version":"1.0.0","#,
    r#""project_key":"default","created_by":"admin","#,
    r#""created":"2026-01-01T00:00:00.000Z"}"#
);

const RB_PROMOTION_SAMPLE: &str = concat!(
    r#"{"release_bundle_name":"example-bundle","release_bundle_version":"1.0.0","#,
    r#""project_key":"default","environment":"PROD","created_by":"admin","#,
    r#""created":"2026-01-01T00:00:00.000Z"}"#
);

const USER_LOCKED_SAMPLE: &str = r#"{"user_id":"jdoe","realm":"internal"}"#;

/// The catalogue, in the order it is served.
pub static DOMAINS: &[Domain] = &[
    Domain {
        id: "artifact",
        name: "Artifacts",
        service: "artifactory",
        event_types: &[
            repo_event(
                "deployed",
                "Artifact was deployed",
                "An artifact was deployed to a repository",
                ARTIFACT_SAMPLE,
            ),
            repo_event(
                "deleted",
                "Artifact was deleted",
                "An artifact was deleted from a repository",
                ARTIFACT_SAMPLE,
            ),
            repo_event(
                "moved",
                "Artifact was moved",
                "An artifact was moved from a repository",
                ARTIFACT_MOVE_SAMPLE,
            ),
            repo_event(
                "copied",
                "Artifact was copied",
                "An artifact was copied from a repository",
                ARTIFACT_MOVE_SAMPLE,
            ),
            repo_event(
                "cached",
                "Artifact was cached",
                "An artifact was cached in a remote repository",
                ARTIFACT_SAMPLE,
            ),
        ],
    },
    Domain {
        id: "artifact_property",
        name: "Artifact properties",
        service: "artifactory",
        event_types: &[
            repo_event(
                "added",
                "Property was added",
                "A property was added to an artifact or folder",
                PROPERTY_SAMPLE,
            ),
            repo_event(
                "deleted",
                "Property was deleted",
                "A property was deleted from an artifact or folder",
                PROPERTY_SAMPLE,
            ),
        ],
    },
    Domain {
        id: "docker",
        name: "Docker",
        service: "artifactory",
        event_types: &[
            repo_event(
                "pushed",
                "Docker tag was pushed",
                "A new tag was pushed to a docker repository",
                DOCKER_SAMPLE,
            ),
            repo_event(
                "deleted",
                "Docker tag was deleted",
                "A tag was deleted from a docker repository",
                DOCKER_SAMPLE,
            ),
            repo_event(
                "promoted",
                "Docker tag was promoted",
                "A tag was promoted to another repository",
                DOCKER_PROMOTE_SAMPLE,
            ),
        ],
    },
    Domain {
        id: "build",
        name: "Builds",
        service: "artifactory",
        event_types: &[
            build_event(
                "uploaded",
                "Build was uploaded",
                "A new build run was uploaded",
            ),
            build_event("deleted", "Build was deleted", "A build run was deleted"),
            build_event("promoted", "Build was promoted", "A build run was promoted"),
        ],
    },
    Domain {
        id: "release_bundle_v2",
        name: "Release Bundles v2",
        service: "artifactory",
        event_types: &[
            repo_event(
                "release_bundle_v2_started",
                "Release bundle creation started",
                "The creation of a release bundle version started",
                RB_SAMPLE,
            ),
            repo_event(
                "release_bundle_v2_failed",
                "Release bundle creation failed",
                "The creation of a release bundle version failed",
                RB_SAMPLE,
            ),
            repo_event(
                "release_bundle_v2_completed",
                "Release bundle creation completed",
                "A release bundle version was created",
                RB_SAMPLE,
            ),
        ],
    },
    Domain {
        id: "release_bundle_v2_promotion",
        name: "Release Bundles v2 promotion",
        service: "artifactory",
        event_types: &[
            repo_event(
                "release_bundle_v2_promotion_started",
                "Release bundle promotion started",
                "The promotion of a release bundle version started",
                RB_PROMOTION_SAMPLE,
            ),
            repo_event(
                "release_bundle_v2_promotion_failed",
                "Release bundle promotion failed",
                "The promotion of a release bundle version failed",
                RB_PROMOTION_SAMPLE,
            ),
            repo_event(
                "release_bundle_v2_promotion_completed",
                "Release bundle promotion completed",
                "A release bundle version was promoted",
                RB_PROMOTION_SAMPLE,
            ),
        ],
    },
    Domain {
        id: "user",
        name: "Users",
        service: "access",
        event_types: &[EventType {
            id: "locked",
            name: "User was locked",
            description: "A user was locked out after too many failed logins",
            require_admin: true,
            support_projects: false,
            payload_sample: USER_LOCKED_SAMPLE,
        }],
    },
];

/// The domain with this id.
pub fn domain(id: &str) -> Option<&'static Domain> {
    DOMAINS.iter().find(|d| d.id == id)
}

/// The event type `ty` of domain `domain_id`.
pub fn event_type(domain_id: &str, ty: &str) -> Option<&'static EventType> {
    domain(domain_id)?.event_types.iter().find(|t| t.id == ty)
}

fn event_type_json(t: &EventType) -> Value {
    json!({
        "id": t.id,
        "name": t.name,
        "description": t.description,
        "payload_sample": t.payload_sample,
        "require_admin": t.require_admin,
        "support_projects": t.support_projects,
    })
}

/// The catalogue as served.
pub fn catalogue_json() -> Value {
    Value::Array(
        DOMAINS
            .iter()
            .map(|d| {
                json!({
                    "id": d.id,
                    "name": d.name,
                    "service": d.service,
                    "event_types": d.event_types.iter().map(event_type_json).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

async fn list_domains(_: BearerOnly, _: CompatUser) -> Json<Value> {
    Json(catalogue_json())
}

/// `GET /event/api/v1/domains`.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route("/event/api/v1/domains", get(list_domains))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    fn ids(d: &Domain) -> Vec<&'static str> {
        let mut v: Vec<_> = d.event_types.iter().map(|t| t.id).collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn domains_and_types_as_required() {
        let want: &[(&str, &str, &[&str])] = &[
            (
                "artifact",
                "artifactory",
                &["cached", "copied", "deleted", "deployed", "moved"],
            ),
            ("artifact_property", "artifactory", &["added", "deleted"]),
            ("docker", "artifactory", &["deleted", "promoted", "pushed"]),
            ("build", "artifactory", &["deleted", "promoted", "uploaded"]),
            (
                "release_bundle_v2",
                "artifactory",
                &[
                    "release_bundle_v2_completed",
                    "release_bundle_v2_failed",
                    "release_bundle_v2_started",
                ],
            ),
            (
                "release_bundle_v2_promotion",
                "artifactory",
                &[
                    "release_bundle_v2_promotion_completed",
                    "release_bundle_v2_promotion_failed",
                    "release_bundle_v2_promotion_started",
                ],
            ),
            ("user", "access", &["locked"]),
        ];
        for (id, service, types) in want {
            let d = domain(id).unwrap_or_else(|| panic!("missing domain {id}"));
            assert_eq!(d.service, *service, "{id}");
            assert_eq!(ids(d), *types, "{id}");
        }
        assert!(domain("release_bundle").is_none());
    }

    #[test]
    fn flags_per_type() {
        for id in ["artifact", "artifact_property", "docker"] {
            for t in domain(id).unwrap().event_types {
                assert!(t.support_projects && !t.require_admin, "{id}.{}", t.id);
            }
        }
        for t in domain("build").unwrap().event_types {
            assert!(t.support_projects && t.require_admin, "build.{}", t.id);
        }
        assert!(!event_type("user", "locked").unwrap().support_projects);
    }

    #[test]
    fn samples_are_json_objects() {
        for d in DOMAINS {
            for t in d.event_types {
                let v: Value = serde_json::from_str(t.payload_sample)
                    .unwrap_or_else(|e| panic!("{}.{}: {e}", d.id, t.id));
                assert!(v.is_object(), "{}.{}", d.id, t.id);
            }
        }
        let deployed: Value =
            serde_json::from_str(event_type("artifact", "deployed").unwrap().payload_sample)
                .unwrap();
        for k in ["repo_key", "path", "name", "sha256", "size", "user_context"] {
            assert!(deployed.get(k).is_some(), "deployed sample lacks {k}");
        }
        assert!(ARTIFACT_SAMPLE.contains(USER_CONTEXT));
    }

    #[test]
    fn event_type_lookup() {
        assert_eq!(event_type("docker", "pushed").unwrap().id, "pushed");
        assert!(event_type("docker", "uploaded").is_none());
        assert!(event_type("nope", "deployed").is_none());
    }

    #[tokio::test]
    async fn anonymous_is_refused() {
        let app: Router = routes();
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/event/api/v1/domains")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        #[allow(clippy::disallowed_methods)]
        // STREAMING-EXEMPT: test reads a small, bounded error body
        let body = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        assert!(!body.is_empty());
    }

    #[test]
    fn served_shape() {
        let v = catalogue_json();
        let arr = v.as_array().unwrap();
        assert_eq!(arr.len(), DOMAINS.len());
        for d in arr {
            for k in ["id", "name", "service", "event_types"] {
                assert!(d.get(k).is_some(), "{d}");
            }
            for t in d["event_types"].as_array().unwrap() {
                for k in [
                    "id",
                    "name",
                    "description",
                    "payload_sample",
                    "require_admin",
                    "support_projects",
                ] {
                    assert!(t.get(k).is_some(), "{t}");
                }
                assert!(t["payload_sample"].is_string());
            }
        }
    }
}
