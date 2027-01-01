//! Project scoping of the Xray governance objects (REQ-XRAY-POLICIES-076/081).
//!
//! An instance admin is never filtered. Anyone else sees and edits a
//! project's policies and watches through the roles of their project
//! membership (directly or through a group): the project `ADMIN` role and the
//! `MANAGE_POLICIES_*` / `MANAGE_WATCHES*` actions grant read and write,
//! `READ_POLICIES_*` / `READ_WATCHES*` grant read. Global objects stay
//! admin-only for writes and invisible to non-admins.

use std::collections::HashMap;

use arsenal_store::StorePool;
use axum::http::StatusCode;

use crate::api::middleware::auth::AuthExtension;
use crate::compat::auth::is_unscoped_admin;
use crate::compat::error::XrayError;

/// What a caller may do with one project's Xray objects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rights {
    pub read: bool,
    pub manage: bool,
}

impl Rights {
    fn merge(self, other: Rights) -> Rights {
        Rights {
            read: self.read || other.read,
            manage: self.manage || other.manage,
        }
    }
}

/// The rights one role grants.
pub fn role_rights(role_type: &str, actions: &[String]) -> Rights {
    if role_type == "ADMIN" {
        return Rights {
            read: true,
            manage: true,
        };
    }
    let manage = actions
        .iter()
        .any(|a| a.starts_with("MANAGE_POLICIES") || a.starts_with("MANAGE_WATCHES"));
    let read = manage
        || actions
            .iter()
            .any(|a| a.starts_with("READ_POLICIES") || a.starts_with("READ_WATCHES"));
    Rights { read, manage }
}

/// Who is calling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    Admin,
    /// A non-admin with their rights per project key.
    Member(HashMap<String, Rights>),
}

impl Caller {
    pub async fn load(db: &StorePool, user: &AuthExtension) -> arsenal_store::Result<Self> {
        if is_unscoped_admin(user) {
            return Ok(Self::Admin);
        }
        let rows: Vec<(String, String, Vec<String>)> = arsenal_store::query_as(
            "SELECT p.key, r.type, r.actions
               FROM compat_ax_project_members m
               JOIN projects p ON p.id = m.project_id
               JOIN compat_ax_roles r
                 ON r.name = ANY(m.roles)
                AND (r.project_id = m.project_id OR r.project_id IS NULL)
              WHERE m.user_id = $1
                 OR m.group_id IN (SELECT group_id FROM user_group_members WHERE user_id = $1)",
        )
        .bind(user.user_id)
        .fetch_all(db)
        .await?;
        let mut rights: HashMap<String, Rights> = HashMap::new();
        for (key, role_type, actions) in rows {
            let r = role_rights(&role_type, &actions);
            let e = rights.entry(key).or_default();
            *e = e.merge(r);
        }
        Ok(Self::Member(rights))
    }

    pub fn is_admin(&self) -> bool {
        matches!(self, Self::Admin)
    }

    /// The rights on `project` (`None`: a global object).
    pub fn rights(&self, project: Option<&str>) -> Rights {
        match (self, project) {
            (Self::Admin, _) => Rights {
                read: true,
                manage: true,
            },
            (Self::Member(_), None) => Rights::default(),
            (Self::Member(m), Some(k)) => m.get(k).copied().unwrap_or_default(),
        }
    }

    pub fn may_read(&self, project: Option<&str>) -> bool {
        self.rights(project).read
    }

    pub fn may_manage(&self, project: Option<&str>) -> bool {
        self.rights(project).manage
    }

    /// `403 Permission denied` unless `ok`.
    pub fn require(ok: bool) -> Result<(), XrayError> {
        if ok {
            Ok(())
        } else {
            Err(XrayError::permission_denied())
        }
    }
}

/// The Xray role actions the Access role API accepts (a project role with
/// `READ_POLICIES_SECURITY` grants policy reads, REQ-XRAY-POLICIES-081).
pub const ROLE_ACTIONS: &[&str] = &[
    "READ_POLICIES_SECURITY",
    "READ_POLICIES_LICENSE",
    "READ_POLICIES_OPERATIONAL_RISK",
    "MANAGE_POLICIES_SECURITY",
    "MANAGE_POLICIES_LICENSE",
    "MANAGE_POLICIES_OPERATIONAL_RISK",
    "READ_WATCHES",
    "MANAGE_WATCHES",
];

/// Whether `action` is one of [`ROLE_ACTIONS`].
pub fn is_role_action(action: &str) -> bool {
    ROLE_ACTIONS.contains(&action)
}

/// Whether the project `key` exists.
pub async fn project_exists(db: &StorePool, key: &str) -> arsenal_store::Result<bool> {
    arsenal_store::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE key = $1)")
        .bind(key)
        .fetch_one(db)
        .await
}

/// `404` for an unknown project key.
pub fn project_not_found(key: &str) -> XrayError {
    XrayError::new(
        StatusCode::NOT_FOUND,
        format!("Project {key} was not found"),
    )
}

/// A database failure as an Xray `500`.
pub fn db_error(e: arsenal_store::Error) -> XrayError {
    tracing::warn!(error = %e, "compat xray database error");
    XrayError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn role_rights_by_type_and_action() {
        assert_eq!(
            role_rights("ADMIN", &[]),
            Rights {
                read: true,
                manage: true
            }
        );
        assert_eq!(
            role_rights("CUSTOM", &s(&["READ_POLICIES_SECURITY"])),
            Rights {
                read: true,
                manage: false
            }
        );
        assert_eq!(
            role_rights("CUSTOM", &s(&["MANAGE_POLICIES_LICENSE"])),
            Rights {
                read: true,
                manage: true
            }
        );
        assert_eq!(
            role_rights("PREDEFINED", &s(&["READ_REPOSITORY"])),
            Rights::default()
        );
    }

    #[test]
    fn xray_role_actions_are_accepted_by_access() {
        assert!(is_role_action("READ_POLICIES_SECURITY"));
        assert!(!is_role_action("MANAGE_XRAY_METADATA"));
        let ok = crate::compat::access::roles::validate_actions(&["READ_POLICIES_SECURITY".into()]);
        assert!(ok.is_ok());
    }

    #[test]
    fn caller_rights() {
        let admin = Caller::Admin;
        assert!(admin.may_manage(None) && admin.may_read(Some("x")));
        let mut m = HashMap::new();
        m.insert(
            "a".to_string(),
            Rights {
                read: true,
                manage: false,
            },
        );
        let member = Caller::Member(m);
        assert!(member.may_read(Some("a")));
        assert!(!member.may_manage(Some("a")));
        assert!(!member.may_read(Some("b")));
        assert!(!member.may_read(None));
        assert!(!member.is_admin());
        assert_eq!(
            Caller::require(false).unwrap_err(),
            XrayError::permission_denied()
        );
        assert!(Caller::require(true).is_ok());
    }
}
