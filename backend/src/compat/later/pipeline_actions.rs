//! The Pipelines role actions Access keeps although Pipelines is gone
//! (PLAN-rest R.1, REQ-OTHER-PRODUCTS-006). The predefined roles get them in
//! migration `1232_compat_later_access_rules.sql` (same table as
//! [`PREDEFINED`]); `compat/access/roles.rs` admits them through
//! [`is_action`] and refuses [`ADMIN_ONLY`] on custom roles.

/// The Pipelines action names.
pub const ACTIONS: &[&str] = &[
    "TRIGGER_PIPELINE",
    "READ_SOURCES_PIPELINE",
    "MANAGE_SOURCES_PIPELINE",
    "READ_INTEGRATIONS_PIPELINE",
    "MANAGE_INTEGRATIONS_PIPELINE",
    "READ_POOLS_PIPELINE",
    "MANAGE_POOLS_PIPELINE",
    "MANAGE_RESOURCES",
];

/// Actions only an `ADMIN` role may carry.
pub const ADMIN_ONLY: &[&str] = &["MANAGE_RESOURCES"];

/// The original's refusal of an admin action on a custom role.
pub const ADMIN_ACTION_REFUSED: &str = "Could not set admin action to non-admin role.";

/// The original's answer to an unknown action name (a JSON enum parse error).
pub const UNKNOWN_ACTION: &str = "Error occurred when parsing the json input";

/// Which predefined role carries which Pipelines actions.
pub const PREDEFINED: &[(&str, &[&str])] = &[
    (
        "Developer",
        &[
            "READ_SOURCES_PIPELINE",
            "TRIGGER_PIPELINE",
            "READ_INTEGRATIONS_PIPELINE",
            "READ_POOLS_PIPELINE",
        ],
    ),
    ("Contributor", &READS),
    ("Viewer", &READS),
    ("Security Manager", &READS),
    (
        "Release Manager",
        &[
            "MANAGE_SOURCES_PIPELINE",
            "MANAGE_INTEGRATIONS_PIPELINE",
            "MANAGE_POOLS_PIPELINE",
        ],
    ),
    ("Project Admin", ACTIONS),
];

const READS: [&str; 3] = [
    "READ_SOURCES_PIPELINE",
    "READ_INTEGRATIONS_PIPELINE",
    "READ_POOLS_PIPELINE",
];

pub fn is_action(action: &str) -> bool {
    ACTIONS.contains(&action)
}

/// `Some(message)` when a role of `role_type` may not carry `actions`.
pub fn admin_action_refusal(role_type: &str, actions: &[String]) -> Option<&'static str> {
    (role_type != "ADMIN" && actions.iter().any(|a| ADMIN_ONLY.contains(&a.as_str())))
        .then_some(ADMIN_ACTION_REFUSED)
}

/// The original's refusal of a built-in role description edit
/// (REQ-LATER-MISC-031).
pub fn description_not_editable(role: &str) -> String {
    format!("Role description conflict. role description is not editable; role: {role}")
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_seeds_the_pipeline_grants() {
        let seed = include_str!("../../../store/src/seed.sql");
        for (role, actions) in PREDEFINED {
            let row = seed
                .lines()
                .find(|line| {
                    line.contains("compat_ax_roles") && line.contains(&format!("'{role}'"))
                })
                .unwrap();
            for action in *actions {
                assert!(row.contains(&format!("\"{action}\"")), "{role} {action}");
            }
        }
    }

    #[test]
    fn admin_only_actions() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            admin_action_refusal("CUSTOM_GLOBAL", &s(&["MANAGE_RESOURCES"])),
            Some(ADMIN_ACTION_REFUSED)
        );
        assert_eq!(
            admin_action_refusal("ADMIN", &s(&["MANAGE_RESOURCES"])),
            None
        );
        assert_eq!(
            admin_action_refusal("CUSTOM", &s(&["TRIGGER_PIPELINE"])),
            None
        );
        assert!(is_action("MANAGE_POOLS_PIPELINE"));
        assert!(!is_action("MANAGE_PIPELINES"));
        assert!(description_not_editable("Project Admin")
            .starts_with("Role description conflict. role description is not editable;"));
    }
}
