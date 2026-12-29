//! Project labels are namespaced native repository labels. Each attachment
//! records the digest as well, so moving a mutable tag cannot label new bytes.
use super::*;
use crate::{
    api::handlers::repositories::require_repo_action,
    services::{
        quarantine_service::invalidate_listing_decisions,
        repository_label_service::RepositoryLabel, sync_policy_service::SyncPolicyService,
    },
};

const PREFIX: &str = "harbor.project.";
fn link(label: &RepositoryLabel) -> String {
    format!("harbor.artifact.{}", label.id)
}
fn view(label: &RepositoryLabel) -> Value {
    let meta: Value = serde_json::from_str(&label.label_value).unwrap_or_default();
    json!({"id":id(label.id.as_bytes()),"name":label.label_key.strip_prefix(PREFIX).unwrap_or(&label.label_key),
        "scope":"p","project_id":short_id(label.repository_id),"creation_time":label.created_at,
        "color":meta["color"],"description":meta["description"]})
}
async fn load(state: &SharedState, ids: &[Uuid]) -> Result<Vec<RepositoryLabel>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    Ok(arsenal_store::query_as(
        "SELECT id,repository_id,label_key,label_value,created_at FROM repository_labels \
         WHERE repository_id = ANY($1) AND starts_with(label_key,$2) ORDER BY label_key,id",
    )
    .bind(ids.to_vec())
    .bind(PREFIX)
    .fetch_all(&state.db)
    .await?)
}
async fn all(state: &SharedState, user: &AuthExtension) -> Result<Vec<RepositoryLabel>> {
    let ids = projects::visible(state, user)
        .await?
        .into_iter()
        .map(|r| r.id)
        .collect::<Vec<_>>();
    load(state, &ids).await
}
fn find(rows: Vec<RepositoryLabel>, number: i64) -> Result<RepositoryLabel> {
    let mut matched = rows.into_iter().filter(|l| id(l.id.as_bytes()) == number);
    let row = matched.next().ok_or(MISSING)?;
    if matched.next().is_some() {
        return Err(Error(Status::CONFLICT, "Ambiguous label"));
    }
    Ok(row)
}

pub(in crate::compat::harbor) async fn labels(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    uri: Uri,
    Query(q): Query<List>,
) -> Result<Response> {
    if q.scope.as_deref().is_some_and(|s| s != "p") {
        return Err(UNSUPPORTED);
    }
    let filters = q.filter(&["name", "project_id", "scope"])?;
    let records = all(&state, &user)
        .await?
        .iter()
        .filter(|l| q.project_id.is_none_or(|p| p == short_id(l.repository_id)))
        .map(view)
        .filter(|v| {
            q.name
                .as_ref()
                .is_none_or(|n| v["name"].as_str().is_some_and(|s| s.contains(n)))
        })
        .filter(|v| {
            filters.iter().all(|(k, f, fuzzy)| match *k {
                "project_id" => f.parse::<i64>().is_ok_and(|project_id| v[*k] == project_id),
                _ => matches(v[*k].as_str().unwrap_or_default(), f, *fuzzy),
            })
        })
        .collect();
    q.send(uri, records, &["name", "creation_time"])
}
pub(in crate::compat::harbor) async fn label(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(number): Path<i64>,
) -> Result<Json<Value>> {
    Ok(Json(view(&find(all(&state, &user).await?, number)?)))
}

#[derive(Deserialize)]
pub(in crate::compat::harbor) struct Definition {
    name: String,
    project_id: i64,
    scope: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    description: String,
}
fn validated_value(def: &Definition) -> Result<String> {
    if def.scope != "p" {
        return Err(UNSUPPORTED);
    }
    if def.name.trim().is_empty() || def.name.len() > 100 || def.name.chars().any(char::is_control)
    {
        return Err(INVALID);
    }
    let value = json!({"color":def.color,"description":def.description}).to_string();
    if value.len() > 256 {
        return Err(INVALID);
    }
    Ok(value)
}

pub(in crate::compat::harbor) async fn update_label(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(number): Path<i64>,
    Json(def): Json<Definition>,
) -> Result<Status> {
    user.require_unscoped_admin("Harbor label definitions")?;
    user.require_scope("write:repositories")?;
    let value = validated_value(&def)?;
    let label = find(all(&state, &user).await?, number)?;
    if def.project_id != short_id(label.repository_id) {
        return Err(INVALID);
    }
    // Preserve the definition UUID, which is the attachment key. A rename
    // must not replace another definition with the same project and name.
    let result = arsenal_store::query(
        "UPDATE repository_labels SET label_key=$3,label_value=$4 \
         WHERE id=$1 AND repository_id=$2 AND label_key=$5 AND NOT EXISTS \
           (SELECT 1 FROM repository_labels WHERE repository_id=$2 AND label_key=$3 AND id<>$1)",
    )
    .bind(label.id)
    .bind(label.repository_id)
    .bind(format!("{PREFIX}{}", def.name))
    .bind(value)
    .bind(label.label_key)
    .execute(&state.db)
    .await?;
    if result.rows_affected() != 1 {
        return Err(Error(
            Status::CONFLICT,
            "Label already exists or was changed",
        ));
    }
    invalidate_listing_decisions();
    Ok(Status::OK)
}

pub(in crate::compat::harbor) async fn create_label(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Json(def): Json<Definition>,
) -> Result<Response> {
    user.require_unscoped_admin("Harbor label definitions")?;
    user.require_scope("write:repositories")?;
    let value = validated_value(&def)?;
    let mut projects = projects::visible(&state, &user)
        .await?
        .into_iter()
        .filter(|r| short_id(r.id) == def.project_id);
    let repo = projects.next().ok_or(MISSING)?;
    if projects.next().is_some() {
        return Err(Error(Status::CONFLICT, "Ambiguous project"));
    }
    let row: RepositoryLabel = arsenal_store::query_as(
        "INSERT INTO repository_labels (repository_id,label_key,label_value) VALUES ($1,$2,$3) \
         ON CONFLICT (repository_id,label_key) DO NOTHING \
         RETURNING id,repository_id,label_key,label_value,created_at",
    )
    .bind(repo.id)
    .bind(format!("{PREFIX}{}", def.name))
    .bind(value)
    .fetch_optional(&state.db)
    .await?
    .ok_or(Error(Status::CONFLICT, "Label already exists"))?;
    invalidate_listing_decisions();
    created(
        format!("/api/v2.0/labels/{}", id(row.id.as_bytes())),
        view(&row),
    )
}
pub(in crate::compat::harbor) async fn delete_label(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(number): Path<i64>,
) -> Result<Status> {
    user.require_unscoped_admin("Harbor label definitions")?;
    user.require_scope("write:repositories")?;
    let label = find(all(&state, &user).await?, number)?;
    let mut tx = state.db.begin().await?;
    let used: bool = arsenal_store::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM artifact_labels l JOIN artifacts a ON a.id=l.artifact_id \
         WHERE a.repository_id=$1 AND l.label_key=$2 AND a.is_deleted=false AND l.label_value='sha256:' || a.checksum_sha256)"
    )
    .bind(label.repository_id)
    .bind(link(&label))
    .fetch_one(&mut *tx)
    .await?;
    if used {
        return Err(Error(Status::CONFLICT, "Label is attached to an artifact"));
    }
    arsenal_store::query(
        "DELETE FROM repository_labels WHERE id=$1 AND repository_id=$2 AND label_key=$3",
    )
    .bind(label.id)
    .bind(label.repository_id)
    .bind(label.label_key)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    invalidate_listing_decisions();
    Ok(Status::OK)
}

pub(super) async fn attachments(
    state: &SharedState,
    r: &Repository,
    rows: &[Artifact],
) -> Result<BTreeMap<String, Vec<Value>>> {
    let labels = load(state, &[r.id])
        .await?
        .into_iter()
        .map(|l| (link(&l), view(&l)))
        .collect::<BTreeMap<_, _>>();
    let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    if labels.is_empty() {
        return Ok(out);
    }
    let ids = rows
        .iter()
        .flat_map(|a| a.tags.iter().filter_map(|t| t.row_id))
        .collect::<Vec<_>>();
    for page in ids.chunks(500) {
        let pairs: Vec<(String,String)> = arsenal_store::query_as(
            "SELECT DISTINCT l.label_key,l.label_value FROM artifact_labels l JOIN artifacts a ON a.id=l.artifact_id \
             WHERE l.artifact_id=ANY($1) AND l.label_value='sha256:' || a.checksum_sha256 ORDER BY l.label_key"
        )
        .bind(page.to_vec())
        .fetch_all(&state.db)
        .await?;
        for (k, digest) in pairs {
            if let Some(v) = labels.get(&k) {
                let found = out.entry(digest).or_default();
                if !found.contains(v) {
                    found.push(v.clone());
                }
            }
        }
    }
    Ok(out)
}

async fn change(
    state: &SharedState,
    user: &AuthExtension,
    path: Named,
    number: i64,
    attach: bool,
) -> Result<Status> {
    user.require_scope("write:artifacts")?;
    let (repo, _, artifact) = resolve(state, user, path).await?;
    require_repo_action(user, repo.id, "write", &state.permission_service).await?;
    let label = find(load(state, &[repo.id]).await?, number)?;
    let ids = artifact
        .tags
        .iter()
        .filter_map(|t| t.row_id)
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Err(MISSING);
    }
    let key = link(&label);
    let mut tx = state.db.begin().await?;
    let valid: bool = arsenal_store::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM repository_labels \
       WHERE repository_id=$1 AND id=$2 AND label_key=$3)",
    )
    .bind(repo.id)
    .bind(label.id)
    .bind(&label.label_key)
    .fetch_one(&mut *tx)
    .await?;
    if !valid {
        return Err(MISSING);
    }
    let mut affected = 0;
    for row in &ids {
        if attach {
            affected += arsenal_store::query(
                "INSERT INTO artifact_labels (artifact_id,label_key,label_value) \
                 SELECT id,$2,$3 FROM artifacts WHERE id=$1 AND repository_id=$4 AND is_deleted=false AND 'sha256:' || checksum_sha256=$3 \
                 ON CONFLICT (artifact_id,label_key) DO UPDATE SET label_value=$3"
            )
            .bind(row)
            .bind(&key)
            .bind(&artifact.digest)
            .bind(repo.id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        } else {
            affected += arsenal_store::query(
                "DELETE FROM artifact_labels \
                 WHERE artifact_id=$1 AND label_key=$2 AND label_value=$3",
            )
            .bind(row)
            .bind(&key)
            .bind(&artifact.digest)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
    }
    if affected == 0 {
        return Err(MISSING);
    }
    tx.commit().await?;
    invalidate_listing_decisions();
    let sync = SyncPolicyService::new(state.db.clone());
    for row in ids {
        if let Err(e) = sync.evaluate_for_artifact(row).await {
            tracing::warn!(error=%e,"Harbor label sync evaluation failed");
        }
    }
    Ok(Status::OK)
}

#[derive(Deserialize)]
pub(in crate::compat::harbor) struct LabelId {
    id: i64,
}
pub(in crate::compat::harbor) async fn attach_label(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(path): Path<Named>,
    Json(label): Json<LabelId>,
) -> Result<Status> {
    change(&state, &user, path, label.id, true).await
}
pub(in crate::compat::harbor) async fn detach_label(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path((key, name, reference, number)): Path<(String, String, String, i64)>,
) -> Result<Status> {
    change(&state, &user, (key, name, reference), number, false).await
}
