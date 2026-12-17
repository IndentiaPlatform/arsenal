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

#[cfg(test)]
mod tests {
    use super::*;

    const MIGRATION: &str = include_str!("../../../migrations/1000_compat_ax_base.sql");

    /// Migration text with `--` comments removed.
    fn sql() -> String {
        MIGRATION
            .lines()
            .map(|l| l.split("--").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn created_tables(sql: &str) -> Vec<String> {
        sql.split("CREATE TABLE IF NOT EXISTS ")
            .skip(1)
            .filter_map(|rest| rest.split_whitespace().next())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn migration_creates_exactly_the_pinned_tables() {
        assert_eq!(created_tables(&sql()), TABLES);
        assert!(TABLES.iter().all(|t| t.starts_with("compat_ax_")));
    }

    #[test]
    fn every_reference_cascades_on_delete() {
        let sql = sql();
        let refs: Vec<&str> = sql
            .split("REFERENCES ")
            .skip(1)
            .map(|r| r.split(',').next().unwrap_or(r))
            .collect();
        assert!(refs.len() >= 8, "{refs:?}");
        for r in refs {
            assert!(
                r.contains("ON DELETE CASCADE"),
                "reference without cascade: {r}"
            );
        }
    }

    #[test]
    fn migration_alters_no_native_table() {
        let sql = sql();
        assert!(!sql.contains("ALTER TABLE"));
        assert!(!sql.contains("DROP "));
        assert!(!sql.contains("UPDATE "));
    }

    #[test]
    fn seeds_builtin_environments_and_predefined_roles() {
        let sql = sql();
        for e in BUILTIN_ENVIRONMENTS {
            assert!(sql.contains(&format!("'{e}', true")), "{e}");
        }
        assert!(sql.contains("'Project Admin', 'ADMIN'"));
        for r in [
            "Developer",
            "Contributor",
            "Viewer",
            "Release Manager",
            "Security Manager",
            "Model Developer",
            "Model Governor",
        ] {
            assert!(sql.contains(&format!("'{r}', 'PREDEFINED'")), "{r}");
        }
    }

    #[test]
    fn migration_number_is_in_the_access_block() {
        // compat/PLAN-access.md: 1000-1039 access, 1040-1069 platform,
        // 1070-1099 federation.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let ax: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.contains("_compat_ax_"))
            .collect();
        assert!(!ax.is_empty());
        for n in ax {
            let num: u32 = n.split('_').next().unwrap().parse().unwrap();
            assert!((1000..1040).contains(&num), "{n}");
        }
    }
}
