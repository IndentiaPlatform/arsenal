//! Plan task 9.1: the event domains a webhook subscription can filter on,
//! with the event types each supports (REQ-PLATFORM-006, 010, 048).
//!
//! The table is the platform's public webhook catalogue. An event type
//! that is well formed but not listed for its domain is refused with
//! `400` "... isn't supported by the domain".

/// One subscribable event domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Domain {
    pub name: &'static str,
    pub event_types: &'static [&'static str],
}

impl Domain {
    pub fn supports(&self, event_type: &str) -> bool {
        self.event_types.contains(&event_type)
    }
}

/// Every domain, in catalogue order.
pub const DOMAINS: &[Domain] = &[
    Domain {
        name: "artifact",
        event_types: &["deployed", "deleted", "moved", "copied", "cached"],
    },
    Domain {
        name: "artifact_property",
        event_types: &["added", "deleted"],
    },
    Domain {
        name: "docker",
        event_types: &["pushed", "deleted", "promoted"],
    },
    Domain {
        name: "build",
        event_types: &["uploaded", "deleted", "promoted"],
    },
    Domain {
        name: "release_bundle",
        event_types: &["created", "signed", "deleted"],
    },
    Domain {
        name: "distribution",
        event_types: &[
            "distribute_started",
            "distribute_completed",
            "distribute_aborted",
            "distribute_failed",
            "delete_started",
            "delete_completed",
            "delete_failed",
        ],
    },
    Domain {
        name: "artifactory_release_bundle",
        event_types: &[
            "received",
            "delete_started",
            "delete_completed",
            "delete_failed",
        ],
    },
    Domain {
        name: "release_bundle_v2",
        event_types: &[
            "release_bundle_v2_started",
            "release_bundle_v2_completed",
            "release_bundle_v2_failed",
        ],
    },
    Domain {
        name: "release_bundle_v2_promotion",
        event_types: &[
            "release_bundle_v2_promotion_started",
            "release_bundle_v2_promotion_completed",
            "release_bundle_v2_promotion_failed",
        ],
    },
    Domain {
        name: "artifact_lifecycle",
        event_types: &["archive", "restore"],
    },
    Domain {
        name: "user",
        event_types: &["locked"],
    },
];

/// The domain called `name` (exact, case-sensitive).
pub fn domain(name: &str) -> Option<&'static Domain> {
    DOMAINS.iter().find(|d| d.name == name)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_lower_snake() {
        let mut names: Vec<_> = DOMAINS.iter().map(|d| d.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), DOMAINS.len());
        for d in DOMAINS {
            assert!(d
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));
            assert!(!d.event_types.is_empty(), "{}", d.name);
        }
    }

    #[test]
    fn docker_accepts_pushed_and_deleted() {
        let d = domain("docker").unwrap();
        assert!(d.supports("pushed") && d.supports("deleted"));
        assert!(!d.supports("ep_bogus") && !d.supports("deployed"));
    }

    #[test]
    fn artifact_accepts_deployed_and_lookup_is_exact() {
        assert!(domain("artifact").unwrap().supports("deployed"));
        assert!(domain("Artifact").is_none());
        assert!(domain("nosuchdomain").is_none());
    }
}
