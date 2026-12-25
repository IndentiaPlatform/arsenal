//! Project robots are scoped Arsenal service accounts. Keep the token ceiling
//! and the permission grant in agreement. Unknown permissions never fall back
//! to an unscoped token.
use super::*;
use crate::api::handlers::{permissions, service_accounts as sa};

pub(super) const PREFIX: &str = "svc-harbor-";
const TOKEN_NAME: &str = "harbor-project-robot";
type Robot = sa::ServiceAccountSummaryResponse;

fn view(row: &Robot) -> Value {
    json!({"id":id(row.id.as_bytes()),"level":"project","name":row.username,
        "description":row.display_name,"disable":!row.is_active,
        "creation_time":row.created_at,"update_time":row.updated_at})
}

async fn accounts(state: &SharedState, user: &AuthExtension) -> Result<Vec<Robot>> {
    user.require_unscoped_admin("Harbor robots")?;
    let Json(accounts) =
        sa::list_service_accounts(State(state.clone()), Extension(user.clone())).await?;
    // Do not classify an existing, independently managed service account
    // as a revocable Harbor robot just because it has the same prefix.
    let issued: Vec<Uuid> =
        arsenal_store::query_scalar("SELECT DISTINCT user_id FROM api_tokens WHERE name=$1")
            .bind(TOKEN_NAME)
            .fetch_all(&state.db)
            .await?;
    let issued = issued.into_iter().collect::<std::collections::HashSet<_>>();
    Ok(accounts
        .items
        .into_iter()
        .filter(|a| a.username.starts_with(PREFIX) && issued.contains(&a.id))
        .collect())
}

async fn account(state: &SharedState, user: &AuthExtension, number: i64) -> Result<Robot> {
    let mut matched = accounts(state, user)
        .await?
        .into_iter()
        .filter(|r| id(r.id.as_bytes()) == number);
    let robot = matched.next().ok_or(MISSING)?;
    if matched.next().is_some() {
        return Err(Error(Status::CONFLICT, "Ambiguous robot id"));
    }
    Ok(robot)
}
async fn with_permissions(state: &SharedState, robots: &[Robot]) -> Result<Vec<Value>> {
    let mut permissions = std::collections::BTreeMap::<Uuid, Vec<Value>>::new();
    for page in robots.chunks(500) {
        let grants: Vec<(Uuid, String, Vec<String>)> = arsenal_store::query_as(
            "SELECT p.principal_id, r.key, p.actions FROM permissions p \
             JOIN repositories r ON r.id=p.target_id \
             WHERE p.principal_type='service_account' AND p.principal_id=ANY($1) \
             AND p.target_type='repository' ORDER BY r.key",
        )
        .bind(page.iter().map(|robot| robot.id).collect::<Vec<_>>())
        .fetch_all(&state.db)
        .await?;
        for (robot, namespace, actions) in grants {
            let access = actions
                .iter()
                .filter_map(|s| match s.as_str() {
                    "read" => Some(json!({"resource":"repository","action":"pull"})),
                    "write" => Some(json!({"resource":"repository","action":"push"})),
                    _ => None,
                })
                .collect::<Vec<_>>();
            permissions
                .entry(robot)
                .or_default()
                .push(json!({"kind":"project","namespace":namespace,"access":access}));
        }
    }
    Ok(robots
        .iter()
        .map(|robot| {
            let mut data = view(robot);
            data["permissions"] = Value::Array(permissions.remove(&robot.id).unwrap_or_default());
            data
        })
        .collect())
}

pub(super) async fn list(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    uri: Uri,
    Query(q): Query<List>,
) -> Result<Response> {
    let filters = q.filter(&["name", "level"])?;
    let robots = accounts(&state, &user)
        .await?
        .into_iter()
        .filter(|r| {
            filters.iter().all(|(k, f, fuzzy)| {
                matches(
                    if *k == "name" { &r.username } else { "project" },
                    f,
                    *fuzzy,
                )
            })
        })
        .collect::<Vec<_>>();
    let rows = with_permissions(&state, &robots).await?;
    q.send(uri, rows, &["name", "creation_time", "update_time"])
}
pub(super) async fn get(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(number): Path<i64>,
) -> Result<Json<Value>> {
    let robot = account(&state, &user, number).await?;
    Ok(Json(
        with_permissions(&state, &[robot])
            .await?
            .pop()
            .ok_or(MISSING)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewRobot {
    name: String,
    description: Option<String>,
    level: String,
    duration: Option<i64>,
    permissions: Vec<Grant>,
    #[serde(default)]
    disable: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    kind: String,
    namespace: String,
    access: Vec<Access>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    resource: String,
    action: String,
    effect: Option<String>,
}

impl NewRobot {
    fn validate(&self) -> Result<(&str, Vec<&'static str>)> {
        if self.level != "project" || self.disable || self.permissions.len() != 1 {
            return Err(UNSUPPORTED);
        }
        if self.name.trim().is_empty()
            || self
                .duration
                .is_some_and(|v| v != -1 && !(1..=36500).contains(&v))
        {
            return Err(INVALID);
        }
        let grant = &self.permissions[0];
        if grant.kind != "project" || grant.namespace == "*" {
            return Err(UNSUPPORTED);
        }
        let mut actions = vec![];
        for item in &grant.access {
            if item.resource != "repository" || item.effect.as_deref().is_some_and(|v| v != "allow")
            {
                return Err(UNSUPPORTED);
            }
            let action = match item.action.as_str() {
                "pull" => "read",
                "push" => "write",
                _ => return Err(UNSUPPORTED),
            };
            if !actions.contains(&action) {
                actions.push(action);
            }
        }
        if !actions.contains(&"read") {
            return Err(INVALID);
        }
        Ok((&grant.namespace, actions))
    }
}

async fn remove(state: &SharedState, user: &AuthExtension, robot: Uuid) -> Result<()> {
    // Invalidate credentials before removing grants. A partial failure
    // during cleanup must leave the account inactive.
    let _ = sa::update_service_account(
        State(state.clone()),
        Extension(user.clone()),
        Path(robot),
        Json(sa::UpdateServiceAccountRequest {
            display_name: None,
            is_active: Some(false),
        }),
    )
    .await?;
    let grants: Vec<Uuid> = arsenal_store::query_scalar(
        "SELECT id FROM permissions WHERE principal_type='service_account' AND principal_id=$1 AND target_type='repository'",
    )
    .bind(robot).fetch_all(&state.db).await?;
    for permission in grants {
        permissions::delete_permission(
            State(state.clone()),
            Extension(Some(user.clone())),
            Path(permission),
        )
        .await?;
    }
    sa::delete_service_account(State(state.clone()), Extension(user.clone()), Path(robot)).await?;
    Ok(())
}

pub(super) async fn create(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Json(new): Json<NewRobot>,
) -> Result<Response> {
    user.require_unscoped_admin("Harbor robots")?;
    user.require_scope("write")?;
    let (namespace, actions) = new.validate()?;
    let repo = projects::named(&state, &user, namespace).await?;
    let username = format!("{PREFIX}{}", new.name.to_lowercase().replace(' ', "-"));
    let exists: bool =
        arsenal_store::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE username=$1)")
            .bind(username)
            .fetch_one(&state.db)
            .await?;
    if exists {
        return Err(Error(Status::CONFLICT, "Robot name already in use"));
    }
    let Json(account) = sa::create_service_account(
        State(state.clone()),
        Extension(user.clone()),
        Json(sa::CreateServiceAccountRequest {
            name: format!("harbor-{}", new.name),
            description: new.description,
        }),
    )
    .await?;
    let issued = async {
        let grant = json!({
            "principal_type": "service_account",
            "principal_id": account.id,
            "target_type": "repository",
            "target_id": repo.id,
            "actions": actions,
        });
        let _ = permissions::create_permission(
            State(state.clone()),
            Extension(Some(user.clone())),
            Bytes::from(grant.to_string()),
        )
        .await?;
        let days = new.duration.unwrap_or(30);
        let token = sa::CreateTokenRequest {
            name: TOKEN_NAME.to_owned(),
            description: None,
            repo_selector: None,
            token: None,
            scopes: actions
                .iter()
                .map(|action| format!("{action}:artifacts"))
                .collect(),
            repository_ids: Some(vec![repo.id]),
            expires_in_days: (days > 0).then_some(days),
        };
        sa::create_token(
            State(state.clone()),
            Extension(user.clone()),
            Path(account.id),
            crate::api::extractors::Json(token),
        )
        .await
    }
    .await;
    let Json(token) = match issued {
        Ok(token) => token,
        Err(e) => {
            if remove(&state, &user, account.id).await.is_err() {
                tracing::error!(robot_id=%account.id,"Incomplete Harbor robot provisioning requires cleanup");
            }
            return Err(e.into());
        }
    };
    let number = id(account.id.as_bytes());
    let mut r = created(
        format!("/api/v2.0/robots/{number}"),
        json!({"id":number,"name":account.username,
        "creation_time":account.created_at,"expires_at":token.expires_at.map(|t|t.timestamp()).unwrap_or(-1),
        "secret":token.token}),
    )?;
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(r)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Update {
    disable: Option<bool>,
    description: Option<String>,
}

pub(super) async fn update(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(number): Path<i64>,
    Json(changes): Json<Update>,
) -> Result<Status> {
    let robot = account(&state, &user, number).await?;
    if changes.disable.is_none() && changes.description.is_none() {
        return Err(INVALID);
    }
    let _ = sa::update_service_account(
        State(state),
        Extension(user),
        Path(robot.id),
        Json(sa::UpdateServiceAccountRequest {
            display_name: changes.description,
            is_active: changes.disable.map(|d| !d),
        }),
    )
    .await?;
    Ok(Status::OK)
}
pub(super) async fn delete(
    State(state): State<SharedState>,
    CompatUser(user): CompatUser,
    Path(number): Path<i64>,
) -> Result<Status> {
    let robot = account(&state, &user, number).await?;
    remove(&state, &user, robot.id).await?;
    Ok(Status::OK)
}
