//! Native container namespaces. All changes to a namespace and its log entry
//! share one conditional SPARQL update. Readers never receive hidden repos.
mod distribution;
mod evidence;
mod image;
mod mirror;
use super::{
    db::{literal, sha, unavailable, ApiResult, Db},
    files, json, Code, Extension, Identity, Json, State, Value,
};
use axum::extract::Query;
use chrono::Utc;
pub(super) use evidence::evidence;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use uuid::Uuid;

pub(super) use distribution::routes;
type Result<T> = ApiResult<T>;
const BAD: Code = Code::BAD_REQUEST;
const DENY: Code = Code::FORBIDDEN;
const MISSING: Code = Code::NOT_FOUND;
const STALE: Code = Code::CONFLICT;
const LIMIT: Code = Code::PAYLOAD_TOO_LARGE;
fn now() -> i64 {
    Utc::now().timestamp_millis()
}
fn require(ok: bool, code: Code) -> Result<()> {
    ok.then_some(()).ok_or(code)
}
fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.ends_with(|c: char| c.is_ascii_alphanumeric())
}
fn valid_tag(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with(['.', '-'])
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    #[default]
    None,
    Read,
    Write,
    Admin,
}
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Org {
    name: String,
    description: String,
    quota: u64,
    members: Map<String, Role>,
    teams: Map<String, Set<String>>,
    repos: Map<String, Repo>,
}
#[derive(Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Repo {
    description: String,
    internal: bool,
    read_only: bool,
    archived: bool,
    keep: usize,
    mirror: Option<mirror::Rule>,
    users: Map<String, Role>,
    teams: Map<String, Role>,
    blobs: Map<String, u64>,
    images: Map<String, Image>,
    tags: Map<String, Tag>,
    history: Vec<Change>,
    builds: Vec<Value>,
    created: i64,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Image {
    media_type: String,
    size: u64,
    bytes: u64,
    created: i64,
    platform: String,
    labels: Map<String, String>,
    children: Vec<String>,
    layers: Vec<String>,
    subject: Option<String>,
    artifact_type: Option<String>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Tag {
    digest: String,
    updated: i64,
    actor: String,
    expires: Option<i64>,
    locked: bool,
}
impl Tag {
    fn live(&self) -> bool {
        self.expires.is_none_or(|t| t > now())
    }
}
#[derive(Serialize, Deserialize)]
struct Change {
    tag: String,
    previous: Option<String>,
    digest: Option<String>,
    action: String,
    actor: String,
    time: i64,
}
impl Org {
    fn owner(&self, u: &Identity) -> bool {
        u.admin || self.members.get(&u.name) == Some(&Role::Admin)
    }
    fn role(&self, u: &Identity, r: &Repo) -> Role {
        if self.owner(u) {
            return Role::Admin;
        }
        let mut role = self.members.get(&u.name).copied().unwrap_or_default();
        if r.internal {
            role = role.max(Role::Read)
        }
        for (name, grant) in &r.teams {
            if self
                .teams
                .get(name)
                .is_some_and(|team| team.contains(&u.name))
            {
                role = role.max(*grant)
            }
        }
        role.max(r.users.get(&u.name).copied().unwrap_or_default())
    }
    fn access(&self, u: &Identity, name: &str, write: bool) -> Result<&Repo> {
        let repo = self.repos.get(name).ok_or(MISSING)?;
        let role = self.role(u, repo);
        require(!repo.archived && role >= Role::Read, DENY)?;
        require(
            !write || (role >= Role::Write && !repo.read_only && repo.mirror.is_none()),
            DENY,
        )?;
        Ok(repo)
    }
    fn size(&self) -> u64 {
        self.repos
            .values()
            .flat_map(|r| {
                r.blobs
                    .iter()
                    .map(|(d, n)| (d, *n))
                    .chain(r.images.iter().map(|(d, i)| (d, i.size)))
            })
            .collect::<Map<_, _>>()
            .values()
            .sum()
    }
}
impl Repo {
    fn size(&self) -> u64 {
        self.blobs.values().sum::<u64>() + self.images.values().map(|i| i.size).sum::<u64>()
    }
    fn target(&self, s: &str) -> Result<String> {
        if self.images.contains_key(s) {
            return Ok(s.to_owned());
        }
        self.tags
            .get(s)
            .filter(|t| t.live())
            .map(|t| t.digest.clone())
            .ok_or(MISSING)
    }
    fn change(
        &mut self,
        u: &Identity,
        name: &str,
        target: Option<&str>,
        action: &str,
    ) -> Result<()> {
        require(valid_tag(name), BAD)?;
        let old = self.tags.get(name);
        require(!old.is_some_and(|t| t.locked), STALE)?;
        let previous = old.map(|t| t.digest.clone());
        if let Some(d) = target {
            require(self.images.contains_key(d), MISSING)?;
            self.tags.insert(
                name.into(),
                Tag {
                    digest: d.into(),
                    updated: now(),
                    actor: u.name.clone(),
                    expires: None,
                    locked: false,
                },
            );
        } else {
            self.tags.remove(name).ok_or(MISSING)?;
        }
        self.history.push(Change {
            tag: name.into(),
            previous,
            digest: target.map(str::to_owned),
            actor: u.name.clone(),
            action: action.into(),
            time: now(),
        });
        Ok(())
    }
    fn prune(&mut self, u: &Identity) -> Result<()> {
        if self.keep == 0 {
            return Ok(());
        }
        let mut sorted: Vec<_> = self
            .tags
            .iter()
            .filter(|(_, t)| !t.locked && t.live())
            .map(|(k, t)| (t.updated, k.clone()))
            .collect();
        sorted.sort();
        for (_, name) in sorted.drain(..sorted.len().saturating_sub(self.keep)) {
            self.change(u, &name, None, "prune")?;
        }
        Ok(())
    }
}

struct Namespace {
    synced: Vec<(String, usize)>,
    old: Option<String>,
    org: Org,
    version: String,
}
impl Namespace {
    fn parse(raw: &str) -> Result<Self> {
        let v: Value = serde_json::from_str(raw).map_err(unavailable)?;
        let org: Org = serde_json::from_value(v["data"].clone()).map_err(unavailable)?;
        require(
            v["key"] == org.name && component(&org.name),
            Code::SERVICE_UNAVAILABLE,
        )?;
        Ok(Self {
            synced: vec![],
            old: Some(raw.to_owned()),
            org,
            version: v["version"]
                .as_str()
                .ok_or(Code::SERVICE_UNAVAILABLE)?
                .into(),
        })
    }
    async fn load(db: &Db, name: &str) -> Result<Self> {
        require(component(name), BAD)?;
        let g = format!("{}oci", db.ns);
        let rows = db
            .select(&format!(
                "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{g}/{}> a:value ?v }} }} LIMIT 2",
                sha(name)
            ))
            .await?;
        require(rows.len() <= 1, Code::SERVICE_UNAVAILABLE)?;
        let x = Self::parse(rows.first().and_then(|r| r.get("v")).ok_or(MISSING)?)?;
        require(x.org.name == name, Code::SERVICE_UNAVAILABLE)?;
        Ok(x)
    }
    async fn commit(
        &self,
        db: &Db,
        u: &Identity,
        repo: &str,
        action: &str,
        detail: &str,
        write: bool,
    ) -> Result<()> {
        let name = &self.org.name;
        let g = format!("{}oci", db.ns);
        let key = sha(name);
        let old = self
            .old
            .as_deref()
            .map(|s| format!("GRAPH <{g}> {{ <{g}/{key}> a:value {} }}", literal(s)));
        let condition = old.clone().unwrap_or_else(|| {
            format!("FILTER NOT EXISTS {{ GRAPH <{g}> {{ <{g}/{key}> a:value ?v }} }}")
        });
        let event = json!({"org":name,"repo":repo,"actor":u.name,"time":now(),"action":action,"detail":detail});
        let id = Uuid::new_v4();
        let mut add = format!(
            "GRAPH <{g}-log/{key}> {{ <{g}/event/{id}> a:value {} ; a:time {} }}",
            literal(&event.to_string()),
            literal(&now().to_string())
        );
        for (target, count) in &self.synced {
            let change = json!({"org":name,"repo":target,"actor":u.name,"time":now(),"action":"mirror","detail":count.to_string()});
            add.push_str(&format!(
                " GRAPH <{g}-log/{key}> {{ <{g}/event/{}> a:value {} ; a:time {} }}",
                Uuid::new_v4(),
                literal(&change.to_string()),
                literal(&now().to_string())
            ));
        }
        let mut delete = String::new();
        if write {
            if self.org.quota != 0 {
                require(
                    self.org.size() <= self.org.quota,
                    Code::INSUFFICIENT_STORAGE,
                )?;
            }
            let record = json!({"key":name,"version":id,"data":self.org}).to_string();
            require(record.len() <= 8 * 1024 * 1024, LIMIT)?;
            add.push_str(&format!(
                " GRAPH <{g}> {{ <{g}/{key}> a:value {} }}",
                literal(&record)
            ));
            if let Some(s) = old {
                delete = format!("DELETE {{ {s} }} ")
            }
        }
        let resp = db
            .post(
                "update",
                &format!("{delete}INSERT {{ {add} }} WHERE {{ {condition} }}"),
            )
            .await?;
        require(resp["success"] == true, Code::SERVICE_UNAVAILABLE)?;
        require(resp["affected_triples"].as_u64().unwrap_or(0) > 0, STALE)
    }
}
async fn all(db: &Db) -> Result<Vec<Namespace>> {
    let rows = db
        .select(&format!(
            "SELECT ?v WHERE {{ GRAPH <{}oci> {{ ?s a:value ?v }} }}",
            db.ns
        ))
        .await?;
    rows.iter()
        .map(|r| Namespace::parse(r.get("v").ok_or(Code::SERVICE_UNAVAILABLE)?))
        .collect()
}

pub(super) async fn overview(
    State(db): State<Db>,
    Extension(u): Extension<Identity>,
) -> Result<Json<Value>> {
    let mut result = Map::new();
    for ns in all(&db).await? {
        let org = &ns.org;
        let owner = org.owner(&u);
        let mut repos = Map::new();
        for (name, r) in &org.repos {
            let role = org.role(&u, r);
            if role == Role::None || (r.archived && role < Role::Admin) {
                continue;
            }
            let mut view = serde_json::to_value(r).map_err(unavailable)?;
            view["role"] = json!(role);
            view["bytes"] = json!(r.size());
            view["blobs"] = Value::Null;
            if r.mirror.is_some() {
                view["readOnly"] = json!(true);
                view["paused"] = json!(r.read_only);
                if !owner {
                    view["mirror"] = Value::Null;
                }
            }
            if role < Role::Admin {
                view["users"] = json!({});
                view["teams"] = json!({});
            }
            repos.insert(name.clone(), view);
        }
        if !owner && repos.is_empty() && !org.members.contains_key(&u.name) {
            continue;
        }
        let logs=db.select(&format!("SELECT ?v WHERE {{ GRAPH <{}oci-log/{}> {{ ?s a:value ?v ; a:time ?t }} }} ORDER BY DESC(?t) LIMIT 2001",db.ns,sha(&org.name))).await?;
        let mut events = vec![];
        for row in logs.iter().take(2000) {
            let e: Value = serde_json::from_str(row.get("v").ok_or(Code::SERVICE_UNAVAILABLE)?)
                .map_err(unavailable)?;
            if owner || e["repo"].as_str().is_some_and(|s| repos.contains_key(s)) {
                events.push(e)
            }
        }
        let mut out = json!({"name":org.name,"description":org.description,"version":ns.version,"owner":owner,"repos":repos,"events":events,"limited":logs.len()>2000});
        if owner {
            out["teams"] = json!(org.teams);
            out["members"] = json!(org.members);
            out["quota"] = json!(org.quota);
            out["bytes"] = json!(org.size());
        }
        result.insert(org.name.clone(), out);
    }
    Ok(Json(
        json!({"organizations":result,"admin":u.admin,"user":u.name}),
    ))
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Command {
    action: String,
    org: String,
    repo: String,
    version: String,
    description: String,
    quota: u64,
    account: String,
    team: String,
    role: Role,
    tag: String,
    digest: String,
    expires: Option<i64>,
    internal: bool,
    read_only: bool,
    keep: usize,
    source: String,
    path: String,
    arch: String,
    executable: bool,
    from: String,
}
pub(super) async fn update(
    State(db): State<Db>,
    Extension(u): Extension<Identity>,
    Json(c): Json<Command>,
) -> Result<Json<Value>> {
    require(
        component(&c.org)
            && c.description.len() <= 2000
            && c.keep <= 10000
            && c.quota <= 9_000_000_000_000_000,
        BAD,
    )?;
    if c.action == "createOrg" {
        u.require_admin()?;
        let ns = Namespace {
            synced: vec![],
            old: None,
            version: String::new(),
            org: Org {
                name: c.org,
                description: c.description,
                quota: c.quota,
                ..Default::default()
            },
        };
        ns.commit(&db, &u, "", "createOrg", "", true).await?;
        return Ok(Json(json!({"ok":true})));
    }
    let mut ns = Namespace::load(&db, &c.org).await?;
    let org = &mut ns.org;
    let owner = org.owner(&u);
    let role = org
        .repos
        .get(&c.repo)
        .map(|r| org.role(&u, r))
        .unwrap_or_default();
    require(owner || role >= Role::Write, DENY)?;
    require(ns.version == c.version, STALE)?;
    let action = c.action.as_str();
    let mut detail = String::new();
    if matches!(
        action,
        "orgSettings" | "member" | "team" | "teamRemove" | "teamAdd" | "teamDrop" | "createRepo"
    ) {
        require(owner, DENY)?
    } else {
        require(component(&c.repo), BAD)?;
    }
    if matches!(action, "member" | "teamAdd" | "userGrant")
        && (c.role != Role::None || action == "teamAdd")
    {
        require(
            db.read("accounts", &c.account)
                .await?
                .is_some_and(|v| v["data"]["active"] == true),
            MISSING,
        )?;
    }
    if matches!(
        action,
        "team" | "teamRemove" | "teamAdd" | "teamDrop" | "teamGrant"
    ) {
        require(component(&c.team), BAD)?
    }
    let grant = |m: &mut Map<String, Role>, k: &str| {
        if c.role == Role::None {
            m.remove(k);
        } else {
            m.insert(k.into(), c.role);
        }
    };
    let mut log_repo = c.repo.as_str();
    if matches!(
        action,
        "orgSettings" | "member" | "team" | "teamRemove" | "teamAdd" | "teamDrop"
    ) {
        log_repo = "";
    }
    match action {
        "orgSettings" => {
            org.description = c.description;
            org.quota = c.quota;
        }
        "member" => {
            grant(&mut org.members, &c.account);
            detail = format!("{} · {}", c.account, json!(c.role));
        }
        "team" => {
            require(!org.teams.contains_key(&c.team), STALE)?;
            org.teams.insert(c.team.clone(), Set::new());
            detail = c.team;
        }
        "teamRemove" => {
            org.teams.remove(&c.team).ok_or(MISSING)?;
            for r in org.repos.values_mut() {
                r.teams.remove(&c.team);
            }
            detail = c.team;
        }
        "teamAdd" | "teamDrop" => {
            let team = org.teams.get_mut(&c.team).ok_or(MISSING)?;
            if action == "teamAdd" {
                team.insert(c.account.clone());
            } else {
                require(team.remove(&c.account), MISSING)?
            }
            detail = format!("{} · {}", c.team, c.account);
        }
        "createRepo" => {
            require(component(&c.repo), BAD)?;
            require(!org.repos.contains_key(&c.repo), STALE)?;
            org.repos.insert(
                c.repo.clone(),
                Repo {
                    description: c.description,
                    internal: c.internal,
                    created: now(),
                    ..Default::default()
                },
            );
        }
        "mirrorRule" => {
            detail = org.configure_mirror(&c, &u)?;
        }
        "repoSettings" | "archive" | "recover" | "userGrant" | "teamGrant" => {
            require(role == Role::Admin, DENY)?;
            let r = org.repos.get_mut(&c.repo).ok_or(MISSING)?;
            match action {
                "repoSettings" => {
                    r.description = c.description;
                    r.internal = c.internal;
                    r.read_only = c.read_only;
                    r.keep = c.keep;
                }
                "archive" | "recover" => {
                    r.archived = action == "archive";
                }
                "userGrant" => {
                    grant(&mut r.users, &c.account);
                    detail = format!("{} · {}", c.account, json!(c.role));
                }
                _ => {
                    require(org.teams.contains_key(&c.team), MISSING)?;
                    grant(&mut r.teams, &c.team);
                    detail = format!("{} · {}", c.team, json!(c.role));
                }
            }
        }
        _ => {
            org.access(&u, &c.repo, true)?;
            let mirrored = if action == "copy" {
                let source = org.access(&u, &c.from, false)?;
                require(source.images.contains_key(&c.digest), MISSING)?;
                Some(image::closure(source, &c.digest)?)
            } else {
                None
            };
            let r = org.repos.get_mut(&c.repo).ok_or(MISSING)?;
            match action {
                "protect" | "unprotect" | "expire" => {
                    let t = r.tags.get_mut(&c.tag).ok_or(MISSING)?;
                    if action == "expire" {
                        require(!t.locked, STALE)?;
                        require(
                            c.expires.is_none_or(|x| x > now() && x < 253402300800000),
                            BAD,
                        )?;
                        t.expires = c.expires;
                    } else {
                        require(role == Role::Admin, DENY)?;
                        t.locked = action == "protect";
                        if t.locked {
                            t.expires = None;
                        }
                    }
                    detail = c.tag;
                }
                "delete" | "restore" | "tag" | "copy" => {
                    if let Some((images, blobs)) = mirrored {
                        r.images.extend(images);
                        r.blobs.extend(blobs);
                    }
                    if action == "delete" {
                        require(
                            r.tags.get(&c.tag).is_some_and(|t| t.digest == c.digest),
                            STALE,
                        )?;
                    }
                    r.change(
                        &u,
                        &c.tag,
                        (action != "delete").then_some(c.digest.as_str()),
                        action,
                    )?;
                    r.prune(&u)?;
                    detail = format!("{} · {}", c.tag, c.digest);
                }
                "build" => {
                    u.require_admin()?;
                    require(
                        valid_tag(&c.tag) && !r.tags.get(&c.tag).is_some_and(|t| t.locked),
                        STALE,
                    )?;
                    let build = image::build(&db, r, &u, &c).await?;
                    detail = format!(
                        "{} · {}",
                        c.tag,
                        build["status"].as_str().unwrap_or_default()
                    );
                    r.builds.push(build.clone());
                    ns.propagate(&c.repo, &u)?;
                    ns.commit(&db, &u, log_repo, action, &detail, true).await?;
                    return Ok(Json(json!({"build":build})));
                }
                _ => return Err(BAD),
            }
        }
    }
    if matches!(action, "tag" | "restore" | "copy" | "expire" | "protect") {
        ns.propagate(&c.repo, &u)?;
    }
    require(detail.len() <= 1024, BAD)?;
    ns.commit(&db, &u, log_repo, action, &detail, true).await?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
pub(super) struct Ref {
    org: String,
    repo: String,
    digest: String,
}
pub(super) async fn manifest(
    State(db): State<Db>,
    Extension(u): Extension<Identity>,
    Query(q): Query<Ref>,
) -> Result<Json<Value>> {
    let ns = Namespace::load(&db, &q.org).await?;
    let r = ns.org.access(&u, &q.repo, false)?;
    let img = r.images.get(&q.digest).ok_or(MISSING)?;
    let bytes = image::bytes(&db, &q.digest, img.size).await?;
    Ok(Json(serde_json::from_slice(&bytes).map_err(unavailable)?))
}
