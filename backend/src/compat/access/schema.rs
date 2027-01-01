//! The Access wave's own tables (migration `1000_compat_ax_base.sql`).
//!
//! Everything else the wave stores lives in native rows (`users`, `groups`,
//! `projects`, `repositories`) or in the MVP's compat tables.

/// Tables created by `1000_compat_ax_base.sql`, in creation order.
pub const TABLES: &[&str] = &[
    "compat_ax_roles",
    "compat_ax_environments",
    "compat_ax_project_config",
    "compat_ax_project_members",
    "compat_ax_repo_shares",
];

/// Global environments that always exist and cannot be renamed or deleted.
pub const BUILTIN_ENVIRONMENTS: &[&str] = &["DEV", "PROD"];

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tenant_projection_includes_access_tables_and_builtin_environments() {
        let sql = include_str!("../../../store/src/schema.sql");
        for table in TABLES {
            let start = format!("CREATE TABLE \"{table}\" (");
            let body = sql
                .split_once(&start)
                .unwrap()
                .1
                .split_once("\n);")
                .unwrap()
                .0;
            for reference in body.lines().filter(|line| line.contains("REFERENCES ")) {
                assert!(reference.contains("ON DELETE CASCADE"), "{reference}");
            }
        }
        let seed = include_str!("../../../store/src/seed.sql");
        for env in BUILTIN_ENVIRONMENTS {
            assert!(seed
                .lines()
                .any(|line| line.contains("compat_ax_environments")
                    && line.contains(&format!("'{env}'"))));
        }
    }
}
