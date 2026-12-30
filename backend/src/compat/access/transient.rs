//! Transient users of group-scoped access tokens (plan task 4.2,
//! REQ-ACCESS-033).
//!
//! An instance-wide admin may mint an `applied-permissions/groups:<g>` token
//! for a username that does not exist; the token then carries exactly those
//! groups' grants. The native gates resolve every token to a `users` row, so
//! the subject is backed by one ([`subject`]):
//! - a service account (hidden from the user lists) with no password, so it
//!   can never log in; never admin; an unroutable `.invalid` e-mail so no
//!   SSO or LDAP login can link to it;
//! - marked in `compat_ax_transient_users`, so a later group token for the
//!   same name may add a membership to it and never to a real user;
//! - holding nothing but its memberships of the groups its tokens named.
//!
//! The token's own ceiling (the groups' grants, see
//! [`crate::compat::access_tokens::group_ceiling`]) still narrows every
//! request, so a transient user whose tokens named groups `a` and `b` holds
//! through an `a` token only what `a` grants.
//!
//! Limits: the row outlives its tokens, and while it exists a real user of
//! that name cannot be created.

use arsenal_store::StorePool;
use uuid::Uuid;

use crate::compat::error::ArtifactoryError;
use crate::error::AppError;

/// Longest transient username accepted.
const MAX_NAME: usize = 64;

fn db_err(e: arsenal_store::Error) -> ArtifactoryError {
    AppError::Database(e.to_string()).into()
}

/// Whether `name` may name a transient user: 1..=64 of `[A-Za-z0-9._@-]`,
/// not starting with `_` (reserved for system accounts such as
/// `_ak_scanner`) or a dot.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.starts_with(['_', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '-'))
}

fn does_not_exist(name: &str) -> ArtifactoryError {
    ArtifactoryError::bad_request(format!("User {name} does not exist"))
}

/// The subject of a token an unscoped admin mints for `name` with the group
/// scope `groups` (`None` for any other scope).
///
/// An active user of that name is returned as is, unless it is transient:
/// then it also becomes a member of `groups`. With no such user, a group
/// scope creates a transient one; any other scope is `400`. The groups must
/// exist (`400` otherwise) before anything is written.
pub async fn subject(
    db: &StorePool,
    name: &str,
    groups: Option<&[String]>,
) -> Result<Uuid, ArtifactoryError> {
    let existing: Option<(Uuid, bool)> = arsenal_store::query_as(
        "SELECT u.id, t.user_id IS NOT NULL FROM users u \
         LEFT JOIN compat_ax_transient_users t ON t.user_id = u.id \
         WHERE u.username = $1 AND u.is_active",
    )
    .bind(name)
    .fetch_optional(db)
    .await
    .map_err(db_err)?;
    let groups = match (existing, groups) {
        (Some((id, false)), _) | (Some((id, true)), None) => return Ok(id),
        (None, None) => return Err(does_not_exist(name)),
        (_, Some(groups)) => groups,
    };
    if !valid_name(name) {
        return Err(does_not_exist(name));
    }
    let group_ids = group_ids(db, groups).await?;
    let mut tx = db.begin().await.map_err(db_err)?;
    let id = match existing {
        Some((id, _)) => id,
        None => create(&mut tx, name)
            .await?
            .ok_or_else(|| does_not_exist(name))?,
    };
    arsenal_store::query(
        "INSERT INTO user_group_members (user_id, group_id) \
         SELECT $1, g FROM unnest($2::uuid[]) g ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&group_ids)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(id)
}

/// The ids of `groups`; `400` for an unknown one.
async fn group_ids(db: &StorePool, groups: &[String]) -> Result<Vec<Uuid>, ArtifactoryError> {
    let known: Vec<(Uuid, String)> =
        arsenal_store::query_as("SELECT id, name FROM groups WHERE name = ANY($1)")
            .bind(groups)
            .fetch_all(db)
            .await
            .map_err(db_err)?;
    if let Some(missing) = groups.iter().find(|g| !known.iter().any(|(_, n)| n == *g)) {
        return Err(ArtifactoryError::bad_request(format!(
            "Group {missing} does not exist"
        )));
    }
    Ok(known.into_iter().map(|(id, _)| id).collect())
}

/// Create the transient row; `None` when the name was taken meanwhile (or
/// by an inactive user, which is never revived).
async fn create(
    tx: &mut arsenal_store::Transaction<'_, arsenal_store::Graph>,
    name: &str,
) -> Result<Option<Uuid>, ArtifactoryError> {
    let id: Option<Uuid> = arsenal_store::query_scalar(
        "INSERT INTO users (username, email, auth_provider, is_active, is_admin, \
         is_service_account, must_change_password, password_hash, display_name) \
         VALUES ($1, $2, 'local', true, false, true, false, NULL, $1) \
         ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(name)
    .bind(format!("{}@transient.invalid", Uuid::new_v4()))
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?;
    if let Some(id) = id {
        arsenal_store::query("INSERT INTO compat_ax_transient_users (user_id) VALUES ($1)")
            .bind(id)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
    }
    Ok(id)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_names_are_plain_and_never_reserved() {
        for ok in ["ghost", "a.b-c_d@x", "acghost33-261201130017277", "A1"] {
            assert!(valid_name(ok), "{ok}");
        }
        let long = "a".repeat(MAX_NAME + 1);
        for bad in [
            "",
            "_ak_scanner",
            ".hidden",
            "a b",
            "a/b",
            "a:b",
            "ü",
            long.as_str(),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert!(valid_name(&"a".repeat(MAX_NAME)));
    }

    fn uniq(p: &str) -> String {
        format!("{p}-{}", &Uuid::new_v4().simple().to_string()[..12])
    }

    async fn group(db: &StorePool, name: &str) -> Uuid {
        arsenal_store::query_scalar("INSERT INTO groups (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(db)
            .await
            .unwrap()
    }

    async fn members(db: &StorePool, user: Uuid) -> Vec<Uuid> {
        let mut v: Vec<Uuid> = arsenal_store::query_scalar(
            "SELECT group_id FROM user_group_members WHERE user_id = $1",
        )
        .bind(user)
        .fetch_all(db)
        .await
        .unwrap();
        v.sort();
        v
    }

    /// A group scope creates a non-login, non-admin, hidden transient user
    /// holding only those memberships; a later group token adds to it; a
    /// non-group scope or an unknown group creates nothing; a real user is
    /// never given a membership.
    #[tokio::test]
    async fn transient_subject_lifecycle() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let (ga, gb) = (uniq("tga"), uniq("tgb"));
        let (ia, ib) = (group(&db, &ga).await, group(&db, &gb).await);
        let ghost = uniq("ghost");

        let none = subject(&db, &ghost, None).await.unwrap_err();
        assert_eq!(none.status, axum::http::StatusCode::BAD_REQUEST);
        let unknown = vec![uniq("nogroup")];
        assert!(subject(&db, &ghost, Some(&unknown)).await.is_err());
        let n: i64 = arsenal_store::query_scalar("SELECT count(*) FROM users WHERE username = $1")
            .bind(&ghost)
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(n, 0, "a refused mint must create nothing");

        let id = subject(&db, &ghost, Some(std::slice::from_ref(&ga)))
            .await
            .unwrap();
        let row: (bool, bool, bool, Option<String>) = arsenal_store::query_as(
            "SELECT is_admin, is_service_account, is_active, password_hash FROM users WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(row, (false, true, true, None));
        assert_eq!(members(&db, id).await, vec![ia]);

        let again = subject(&db, &ghost, Some(std::slice::from_ref(&gb)))
            .await
            .unwrap();
        assert_eq!(again, id);
        let mut both = vec![ia, ib];
        both.sort();
        assert_eq!(members(&db, id).await, both);
        assert_eq!(subject(&db, &ghost, None).await.unwrap(), id);

        // A real user is returned as is and never joins a group.
        let real = uniq("real");
        let rid: Uuid = arsenal_store::query_scalar(
            "INSERT INTO users (username, email) VALUES ($1, $1 || '@x.test') RETURNING id",
        )
        .bind(&real)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(
            subject(&db, &real, Some(std::slice::from_ref(&ga)))
                .await
                .unwrap(),
            rid
        );
        assert!(members(&db, rid).await.is_empty());

        for u in [id, rid] {
            arsenal_store::query("DELETE FROM users WHERE id = $1")
                .bind(u)
                .execute(&db)
                .await
                .unwrap();
        }
        arsenal_store::query("DELETE FROM groups WHERE id = ANY($1)")
            .bind(vec![ia, ib])
            .execute(&db)
            .await
            .unwrap();
    }
}
