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

#[cfg(test)]
mod tests {
    use super::*;

    const MIGRATION: &str = include_str!("../../../migrations/1232_compat_later_access_rules.sql");

    #[test]
    fn migration_seeds_exactly_the_table() {
        for (role, actions) in PREDEFINED {
            for a in *actions {
                assert!(
                    MIGRATION.contains(&format!("('{role}', '{a}')")),
                    "{role} {a}"
                );
            }
        }
        let pairs = MIGRATION.matches("', '").count();
        let expected: usize = PREDEFINED.iter().map(|(_, a)| a.len()).sum();
        assert_eq!(pairs, expected);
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
