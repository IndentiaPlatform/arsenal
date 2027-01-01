//! Persistence of the compat repository configuration (`compat_repo_config`)
//! and the batch reads behind a config document.

use std::collections::{HashMap, HashSet};

use arsenal_store::StorePool;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::{AppError, Result};
use crate::models::repository::Repository;

use super::model::{PackageType, RClass, RepoView};

/// Key of the upstream username inside the stored config. The password is
/// held by the fork's upstream-auth store only.
pub const USERNAME_FIELD: &str = "username";

/// Key of the declared `url` inside the stored config, kept only when the
/// fork fetches from another upstream ([`super::model::fetch_upstream`]).
pub const URL_FIELD: &str = "url";

fn db_err(e: arsenal_store::Error) -> AppError {
    AppError::Database(e.to_string())
}

/// Insert or replace the compat row of a repository.
pub async fn save(
    db: &StorePool,
    repo_id: Uuid,
    rclass: RClass,
    pkg: &PackageType,
    config: &Map<String, Value>,
) -> Result<()> {
    arsenal_store::query(
        "INSERT INTO compat_repo_config (repository_id, rclass, package_type, config, updated_at) \
         VALUES ($1, $2, $3, $4, now()) \
         ON CONFLICT (repository_id) DO UPDATE \
         SET rclass = EXCLUDED.rclass, package_type = EXCLUDED.package_type, \
             config = EXCLUDED.config, updated_at = now()",
    )
    .bind(repo_id)
    .bind(rclass.as_str())
    .bind(pkg.name)
    .bind(Value::Object(config.clone()))
    .execute(db)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Whether an update must write the `compat_repo_config` row (R19): always
/// when the repository already has one, else only when the update changed a
/// compat-only field. Fields the fork keeps natively
/// ([`super::cache_policy::NATIVE_FIELDS`] and the upstream username, held
/// by the upstream-auth store) never create a row, so updating a native
/// repository through this API does not turn on compat-only rules (the
/// REQ-OCI-023 blob check, highest-member npm `latest`).
pub fn update_needs_row(
    has_row: bool,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> bool {
    if has_row {
        return true;
    }
    let native = |f: &str| f == USERNAME_FIELD || super::cache_policy::NATIVE_FIELDS.contains(&f);
    before
        .keys()
        .chain(after.keys())
        .filter(|f| !native(f))
        .any(|f| before.get(f) != after.get(f))
}

/// Whether the npm virtual `repo_id` answers the highest member `latest`
/// (R34): its compat row sets [`super::model::NPM_LATEST_HIGHEST_FIELD`] to
/// `true`. No row, no field, `false` or a database error: first-member-wins.
pub async fn npm_latest_highest_wins(db: &StorePool, repo_id: Uuid) -> bool {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_repo_config \
         WHERE repository_id = $1 AND config -> $2 = 'true'::jsonb)",
    )
    .bind(repo_id)
    .bind(super::model::NPM_LATEST_HIGHEST_FIELD)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// Like [`is_compat_repo`], with the database error reported.
pub async fn has_row(db: &StorePool, repo_id: Uuid) -> Result<bool> {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_repo_config WHERE repository_id = $1)",
    )
    .bind(repo_id)
    .fetch_one(db)
    .await
    .map_err(db_err)
}

/// Whether `repo_id` was created through the Artifactory API (it has a
/// `compat_repo_config` row). Behaviour that differs from the fork's native
/// rules applies only to such repositories, so a repository made through the
/// native API keeps the native behaviour. A database error answers `false`
/// (native behaviour).
pub async fn is_compat_repo(db: &StorePool, repo_id: Uuid) -> bool {
    arsenal_store::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM compat_repo_config WHERE repository_id = $1)",
    )
    .bind(repo_id)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// The key of an existing repository whose key equals `key` ignoring case
/// (DEEP-REPO-015).
pub async fn existing_key_ci(db: &StorePool, key: &str) -> Result<Option<String>> {
    arsenal_store::query_scalar("SELECT key FROM repositories WHERE lower(key) = lower($1) LIMIT 1")
        .bind(key)
        .fetch_optional(db)
        .await
        .map_err(db_err)
}

/// Live artifacts of a repository (the delete report's count).
pub async fn artifact_count(db: &StorePool, repo_id: Uuid) -> Result<i64> {
    arsenal_store::query_scalar(
        "SELECT count(*) FROM artifacts WHERE repository_id = $1 AND is_deleted = false",
    )
    .bind(repo_id)
    .fetch_one(db)
    .await
    .map_err(db_err)
}

/// Drop a repository from every virtual that lists it (REQ-REPOS-018). The
/// fork's delete job removes the row later; the memberships go now, so a
/// config read right after the delete no longer shows the member.
pub async fn remove_from_virtuals(db: &StorePool, repo_id: Uuid) -> Result<()> {
    arsenal_store::query("DELETE FROM virtual_repo_members WHERE member_repo_id = $1")
        .bind(repo_id)
        .execute(db)
        .await
        .map_err(db_err)?;
    Ok(())
}

/// Build the views of `repos`, in order, with three batch queries.
pub async fn load_views(db: &StorePool, repos: &[Repository]) -> Result<Vec<RepoView>> {
    let ids: Vec<Uuid> = repos.iter().map(|r| r.id).collect();

    let rows: Vec<(Uuid, String, String, Value)> = arsenal_store::query_as(
        "SELECT repository_id, rclass, package_type, config \
         FROM compat_repo_config WHERE repository_id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let mut compat: HashMap<Uuid, (String, String, Value)> = rows
        .into_iter()
        .map(|(id, c, p, v)| (id, (c, p, v)))
        .collect();

    let member_rows: Vec<(Uuid, String)> = arsenal_store::query_as(
        "SELECT vrm.virtual_repo_id, r.key \
         FROM virtual_repo_members vrm JOIN repositories r ON r.id = vrm.member_repo_id \
         WHERE vrm.virtual_repo_id = ANY($1) AND r.key NOT LIKE '~%' \
         ORDER BY vrm.virtual_repo_id, vrm.priority, r.key",
    )
    .bind(&ids)
    .fetch_all(db)
    .await
    .map_err(db_err)?;
    let mut members: HashMap<Uuid, Vec<String>> = HashMap::new();
    for (vid, key) in member_rows {
        members.entry(vid).or_default().push(key);
    }

    let with_auth: HashSet<Uuid> = arsenal_store::query_scalar::<_, Uuid>(
        "SELECT repository_id FROM repository_config \
         WHERE key = 'upstream_auth_type' AND repository_id = ANY($1) \
           AND value IS NOT NULL AND value <> 'none'",
    )
    .bind(&ids)
    .fetch_all(db)
    .await
    .map_err(db_err)?
    .into_iter()
    .collect();

    Ok(repos
        .iter()
        .map(|repo| {
            let stored = compat.remove(&repo.id);
            build_view(
                repo,
                stored,
                members.remove(&repo.id).unwrap_or_default(),
                with_auth.contains(&repo.id),
            )
        })
        .collect())
}

/// The `url` a remote was declared with: the stored [`URL_FIELD`] (taken out
/// of `config`) when the fork fetches from another upstream, else the fork's
/// own upstream.
fn declared_url(config: &mut Map<String, Value>, upstream: Option<&str>) -> Option<String> {
    config
        .remove(URL_FIELD)
        .and_then(|v| v.as_str().map(str::to_string))
        .or_else(|| upstream.map(str::to_string))
}

/// One view from a fork repository and its (optional) compat row.
pub fn build_view(
    repo: &Repository,
    stored: Option<(String, String, Value)>,
    members: Vec<String>,
    has_password: bool,
) -> RepoView {
    let (rclass, package_type, mut config) = match stored {
        Some((c, p, v)) => (
            RClass::parse(&c).unwrap_or_else(|| RClass::of(&repo.repo_type)),
            PackageType::parse(&p)
                .or_else(|| crate::compat::system_repos::package_type(&p))
                .unwrap_or_else(|| PackageType::of(&repo.format)),
            match v {
                Value::Object(m) => m,
                _ => Map::new(),
            },
        ),
        None => (
            RClass::of(&repo.repo_type),
            PackageType::of(&repo.format),
            Map::new(),
        ),
    };
    let username = config
        .remove(USERNAME_FIELD)
        .and_then(|v| v.as_str().map(str::to_string));
    let declared_url = declared_url(&mut config, repo.upstream_url.as_deref());
    config.remove(crate::compat::self_upstream::FIELD);
    RepoView {
        key: repo.key.clone(),
        rclass,
        package_type,
        description: repo.description.clone(),
        url: declared_url,
        username,
        has_password: rclass == RClass::Remote && has_password,
        members,
        config,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_declared_url_wins_over_the_fetch_upstream() {
        let mut config = Map::new();
        config.insert(URL_FIELD.into(), json!("https://files.pythonhosted.org"));
        config.insert("offline".into(), json!(false));
        assert_eq!(
            declared_url(&mut config, Some("https://pypi.org")).as_deref(),
            Some("https://files.pythonhosted.org")
        );
        assert!(!config.contains_key(URL_FIELD));
        assert!(config.contains_key("offline"));
        assert_eq!(
            declared_url(&mut config, Some("https://pypi.org")).as_deref(),
            Some("https://pypi.org")
        );
        assert_eq!(declared_url(&mut config, None), None);
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn only_a_compat_only_change_creates_a_row_on_a_native_repository() {
        let none = Map::new();
        // Description-only (no config change) and native-mapped fields: no row.
        assert!(!update_needs_row(false, &none, &none));
        let native = obj(json!({
            "retrievalCachePeriodSecs": 60,
            "missedRetrievalCachePeriodSecs": 0,
            "offline": true,
            "username": "bob",
        }));
        assert!(!update_needs_row(false, &none, &native));
        // A compat-only field (or the declared PyPI file url) does.
        assert!(update_needs_row(
            false,
            &none,
            &obj(json!({"hardFail": true}))
        ));
        assert!(update_needs_row(
            false,
            &none,
            &obj(json!({URL_FIELD: "https://files.pythonhosted.org"}))
        ));
        // Setting a field to the value it already has is no change.
        let same = obj(json!({"notes": "n"}));
        assert!(!update_needs_row(false, &same, &same));
        // A compat repository keeps its row up to date on every update.
        assert!(update_needs_row(true, &none, &none));
    }
}
