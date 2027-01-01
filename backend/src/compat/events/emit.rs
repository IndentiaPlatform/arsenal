//! The event emitter: turns something that happened in the compat layer into
//! queued deliveries for every enabled subscription it matches.
//!
//! [`emit`] is the single call the handlers make at their seams (deploy,
//! copy/move, delete, property change, build publish, docker push). It never
//! fails the request that triggered it: a database error is logged and the
//! event dropped. With no enabled subscription on the event's domain it costs
//! one indexed query and writes nothing.
//!
//! Matching is a pure function ([`matches`]) over the subscription's
//! `event_filter.criteria`:
//! - artifact family (`artifact`, `artifact_property`, `docker`):
//!   `{anyLocal, anyRemote, anyFederated, repoKeys[], includePatterns[],
//!   excludePatterns[]}`, patterns Ant-style against the path in the repo;
//! - `build`: `{anyBuild, selectedBuilds[], includePatterns[],
//!   excludePatterns[]}` against `data.build_name`;
//! - release bundles: `{anyReleaseBundle, selectedReleaseBundles[], ...}`
//!   against `data.release_bundle_name`;
//! - any other domain (`user`): every event matches.

use arsenal_store::StorePool;
use serde_json::{Map, Value};

use crate::api::SharedState;
use crate::compat::content::policy::ant_match;

/// Who caused the event, rendered as `data.user_context`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserContext {
    pub id: String,
    pub is_token: bool,
    pub realm: String,
}

/// One event, as the handlers describe it.
#[derive(Debug, Clone)]
pub struct CompatEvent {
    /// `artifact`, `artifact_property`, `docker`, `build`, ...
    pub domain: String,
    /// `deployed`, `deleted`, `added`, `uploaded`, ...
    pub event_type: String,
    /// The event's `data` object (without `user_context`, see `actor`).
    pub data: Value,
    /// The repository the criteria are matched on (the source for a
    /// copy/move; a remote's `-cache` key is accepted).
    pub repo_key: Option<String>,
    /// The project of the repository, when the caller already knows it.
    /// Looked up from `repositories.project_id` otherwise.
    pub project_key: Option<String>,
    /// Added to `data` as `user_context` when present.
    pub actor: Option<UserContext>,
    /// The platform base URL the event happened on (`.jpd_origin`).
    pub origin: Option<String>,
}

impl CompatEvent {
    pub fn new(domain: &str, event_type: &str, data: Value) -> Self {
        Self {
            domain: domain.to_string(),
            event_type: event_type.to_string(),
            data,
            repo_key: None,
            project_key: None,
            actor: None,
            origin: None,
        }
    }

    pub fn origin(mut self, origin: &str) -> Self {
        self.origin = Some(origin.trim_end_matches('/').to_string());
        self
    }

    pub fn repo(mut self, repo_key: &str) -> Self {
        self.repo_key = Some(repo_key.to_string());
        self
    }

    pub fn actor(mut self, actor: UserContext) -> Self {
        self.actor = Some(actor);
        self
    }

    /// The `data` object as delivered: the caller's fields plus
    /// `user_context` (an existing one is kept).
    pub fn payload_data(&self) -> Value {
        let mut data = match &self.data {
            Value::Object(m) => m.clone(),
            Value::Null => Map::new(),
            other => return other.clone(),
        };
        if let Some(a) = &self.actor {
            data.entry("user_context").or_insert_with(
                || serde_json::json!({"id": a.id, "is_token": a.is_token, "realm": a.realm}),
            );
        }
        Value::Object(data)
    }

    /// The `path` (artifact family) or name (build, release bundle) that
    /// `includePatterns`/`excludePatterns` are matched against.
    fn pattern_subject(&self) -> Option<&str> {
        let field = match self.domain.as_str() {
            "build" => "build_name",
            d if is_release_bundle(d) => "release_bundle_name",
            _ => "path",
        };
        self.data.get(field).and_then(Value::as_str)
    }
}

/// What the emitter knows about the event's repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoFacts {
    /// `local`, `remote`, `virtual` or `federated`.
    pub class: Option<String>,
    pub project_key: Option<String>,
}

/// An enabled subscription on the event's domain and type.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub key: String,
    pub project_key: Option<String>,
    pub criteria: Value,
}

fn is_artifact_family(domain: &str) -> bool {
    matches!(domain, "artifact" | "artifact_property" | "docker")
}

fn is_release_bundle(domain: &str) -> bool {
    domain.starts_with("release_bundle")
}

fn flag(criteria: &Value, name: &str) -> bool {
    criteria.get(name).and_then(Value::as_bool).unwrap_or(false)
}

fn strings<'a>(criteria: &'a Value, name: &str) -> impl Iterator<Item = &'a str> {
    criteria
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// `includePatterns` (any must match, when given) and `excludePatterns`
/// (none may match).
fn patterns_allow(criteria: &Value, subject: Option<&str>) -> bool {
    let subject = subject.unwrap_or("");
    let mut include = strings(criteria, "includePatterns").peekable();
    if include.peek().is_some() && !include.any(|p| ant_match(p, subject)) {
        return false;
    }
    !strings(criteria, "excludePatterns").any(|p| ant_match(p, subject))
}

/// A remote's cache answers to the remote's key too (`npm-remote-cache`
/// matches `repoKeys:["npm-remote"]`).
fn repo_named(criteria: &Value, repo_key: &str) -> bool {
    let base = repo_key.strip_suffix("-cache");
    strings(criteria, "repoKeys").any(|k| k == repo_key || Some(k) == base)
}

fn repo_selected(sub: &Candidate, ev: &CompatEvent, repo: &RepoFacts) -> bool {
    let Some(repo_key) = ev.repo_key.as_deref() else {
        return false;
    };
    if repo_named(&sub.criteria, repo_key) {
        return true;
    }
    let by_class = match repo.class.as_deref() {
        Some("local") => flag(&sub.criteria, "anyLocal"),
        Some("remote") => flag(&sub.criteria, "anyRemote"),
        Some("federated") => flag(&sub.criteria, "anyFederated"),
        _ => false,
    };
    // A project's `any*` flags cover that project's repositories only.
    let in_scope = match sub.project_key.as_deref() {
        Some(p) => repo.project_key.as_deref() == Some(p),
        None => true,
    };
    by_class && in_scope
}

fn named_selected(criteria: &Value, any: &str, selected: &str, name: Option<&str>) -> bool {
    if flag(criteria, any) {
        return true;
    }
    let explicit = name.is_some_and(|n| strings(criteria, selected).any(|s| s == n));
    // A name matched by `includePatterns` counts as selected even before its
    // first run exists (REQ-INTEGRATIONS-010).
    let by_pattern =
        name.is_some_and(|n| strings(criteria, "includePatterns").any(|p| ant_match(p, n)));
    explicit || by_pattern
}

/// Does the subscription want this event? Domain and event type are already
/// filtered by the candidate query.
pub fn matches(sub: &Candidate, ev: &CompatEvent, repo: &RepoFacts) -> bool {
    let c = &sub.criteria;
    let subject = ev.pattern_subject();
    if is_artifact_family(&ev.domain) {
        repo_selected(sub, ev, repo) && patterns_allow(c, subject)
    } else if ev.domain == "build" {
        named_selected(c, "anyBuild", "selectedBuilds", subject)
            && !strings(c, "excludePatterns").any(|p| ant_match(p, subject.unwrap_or("")))
    } else if is_release_bundle(&ev.domain) {
        named_selected(c, "anyReleaseBundle", "selectedReleaseBundles", subject)
            && !strings(c, "excludePatterns").any(|p| ant_match(p, subject.unwrap_or("")))
    } else {
        true
    }
}

/// Queue the event for every matching enabled subscription. Never fails the
/// caller: errors are logged and the event is dropped.
pub async fn emit(state: &SharedState, ev: CompatEvent) {
    if let Err(e) = emit_to(&state.db, &ev).await {
        tracing::warn!(
            domain = %ev.domain,
            event_type = %ev.event_type,
            error = %e,
            "compat event not queued"
        );
    }
}

/// [`emit`] against a pool; returns how many deliveries were queued.
pub async fn emit_to(db: &StorePool, ev: &CompatEvent) -> Result<usize, arsenal_store::Error> {
    let candidates = candidates(db, ev).await?;
    if candidates.is_empty() {
        return Ok(0);
    }
    let repo = repo_facts(db, ev).await?;
    let keys: Vec<String> = candidates
        .into_iter()
        .filter(|c| matches(c, ev, &repo))
        .map(|c| c.key)
        .collect();
    if keys.is_empty() {
        return Ok(0);
    }
    arsenal_store::query(
        "INSERT INTO compat_event_deliveries \
           (subscription_key, domain, event_type, data, jpd_origin) \
         SELECT k, $2, $3, $4, $5 FROM UNNEST($1::text[]) AS k",
    )
    .bind(&keys)
    .bind(&ev.domain)
    .bind(&ev.event_type)
    .bind(ev.payload_data())
    .bind(&ev.origin)
    .execute(db)
    .await?;
    Ok(keys.len())
}

/// Whether any enabled subscription listens for `domain`/`event_type`: the
/// cheap check before a handler does extra work to describe an event.
pub async fn wanted(db: &StorePool, domain: &str, event_type: &str) -> bool {
    arsenal_store::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM compat_event_subscriptions \
          WHERE enabled AND domain = $1 AND $2 = ANY(event_types))",
    )
    .bind(domain)
    .bind(event_type)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

async fn candidates(
    db: &StorePool,
    ev: &CompatEvent,
) -> Result<Vec<Candidate>, arsenal_store::Error> {
    let rows: Vec<(String, Option<String>, Option<Value>)> = arsenal_store::query_as(
        "SELECT key, project_key, document -> 'event_filter' -> 'criteria' \
           FROM compat_event_subscriptions \
          WHERE enabled AND domain = $1 AND $2 = ANY(event_types)",
    )
    .bind(&ev.domain)
    .bind(&ev.event_type)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(key, project_key, criteria)| Candidate {
            key,
            project_key,
            criteria: criteria.unwrap_or(Value::Null),
        })
        .collect())
}

/// Class and project of the event's repository (a `-cache` key resolves to
/// its remote when no repository has the literal key).
async fn repo_facts(db: &StorePool, ev: &CompatEvent) -> Result<RepoFacts, arsenal_store::Error> {
    let Some(key) = ev.repo_key.as_deref() else {
        return Ok(RepoFacts {
            class: None,
            project_key: ev.project_key.clone(),
        });
    };
    let mut keys = vec![key.to_string()];
    if let Some(base) = key.strip_suffix("-cache") {
        keys.push(base.to_string());
    }
    let row: Option<(String, Option<String>)> = arsenal_store::query_as(
        "SELECT r.repo_type::text, p.key \
           FROM repositories r LEFT JOIN projects p ON p.id = r.project_id \
          WHERE r.key = ANY($1) ORDER BY (r.key = $2) DESC LIMIT 1",
    )
    .bind(&keys)
    .bind(key)
    .fetch_optional(db)
    .await?;
    let (class, project_key) = match row {
        Some((t, p)) => (Some(class_of(&t).to_string()), p),
        None => (None, None),
    };
    Ok(RepoFacts {
        class,
        project_key: ev.project_key.clone().or(project_key),
    })
}

/// Staging repositories are hosted, so they count as local.
fn class_of(repo_type: &str) -> &str {
    match repo_type {
        "staging" => "local",
        other => other,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    fn sub(criteria: Value) -> Candidate {
        Candidate {
            key: "s".into(),
            project_key: None,
            criteria,
        }
    }

    fn local() -> RepoFacts {
        RepoFacts {
            class: Some("local".into()),
            project_key: None,
        }
    }

    fn deployed(repo: &str, path: &str) -> CompatEvent {
        CompatEvent::new(
            "artifact",
            "deployed",
            json!({"repo_key": repo, "path": path}),
        )
        .repo(repo)
    }

    #[test]
    fn repo_keys_select_the_repository() {
        let s = sub(json!({"repoKeys": ["a"]}));
        assert!(matches(&s, &deployed("a", "x/y.bin"), &local()));
        assert!(!matches(&s, &deployed("b", "x/y.bin"), &local()));
    }

    #[test]
    fn remote_cache_answers_to_the_remote_key() {
        let s = sub(json!({"repoKeys": ["npm-remote"]}));
        let remote = RepoFacts {
            class: Some("remote".into()),
            project_key: None,
        };
        assert!(matches(&s, &deployed("npm-remote-cache", "p.tgz"), &remote));
        assert!(matches(&s, &deployed("npm-remote", "p.tgz"), &remote));
    }

    #[test]
    fn any_flags_follow_the_repository_class() {
        let s = sub(json!({"anyLocal": true, "anyRemote": false}));
        assert!(matches(&s, &deployed("a", "f"), &local()));
        let remote = RepoFacts {
            class: Some("remote".into()),
            project_key: None,
        };
        assert!(!matches(&s, &deployed("a", "f"), &remote));
        let fed = sub(json!({"anyFederated": true}));
        let f = RepoFacts {
            class: Some("federated".into()),
            project_key: None,
        };
        assert!(matches(&fed, &deployed("a", "f"), &f));
        assert!(!matches(&fed, &deployed("a", "f"), &local()));
    }

    #[test]
    fn project_scope_limits_any_flags_but_not_named_repos() {
        let mut s = sub(json!({"anyLocal": true, "repoKeys": ["named"]}));
        s.project_key = Some("p1".into());
        assert!(!matches(&s, &deployed("other", "f"), &local()));
        let in_p1 = RepoFacts {
            class: Some("local".into()),
            project_key: Some("p1".into()),
        };
        assert!(matches(&s, &deployed("other", "f"), &in_p1));
        assert!(matches(&s, &deployed("named", "f"), &local()));
    }

    #[test]
    fn include_and_exclude_patterns_filter_the_path() {
        let s = sub(json!({
            "repoKeys": ["a"],
            "includePatterns": ["org/**"],
            "excludePatterns": ["**/*.tmp"]
        }));
        assert!(matches(&s, &deployed("a", "org/x/y.jar"), &local()));
        assert!(!matches(&s, &deployed("a", "com/x/y.jar"), &local()));
        assert!(!matches(&s, &deployed("a", "org/x/y.tmp"), &local()));
    }

    #[test]
    fn an_event_without_a_repository_matches_no_artifact_criteria() {
        let s = sub(json!({"anyLocal": true}));
        let ev = CompatEvent::new("artifact", "deployed", json!({"path": "f"}));
        assert!(!matches(&s, &ev, &RepoFacts::default()));
    }

    fn build(name: &str) -> CompatEvent {
        CompatEvent::new(
            "build",
            "uploaded",
            json!({"build_name": name, "build_number": "1"}),
        )
    }

    #[test]
    fn build_criteria_select_by_name_pattern_or_any() {
        let none = RepoFacts::default();
        assert!(matches(&sub(json!({"anyBuild": true})), &build("b"), &none));
        let named = sub(json!({"selectedBuilds": ["b"]}));
        assert!(matches(&named, &build("b"), &none));
        assert!(!matches(&named, &build("c"), &none));
        let pat = sub(json!({"includePatterns": ["rel-*"]}));
        assert!(matches(&pat, &build("rel-1"), &none));
        assert!(!matches(&pat, &build("dev-1"), &none));
        let ex = sub(json!({"anyBuild": true, "excludePatterns": ["dev-*"]}));
        assert!(!matches(&ex, &build("dev-1"), &none));
        assert!(matches(&ex, &build("rel-1"), &none));
    }

    #[test]
    fn release_bundle_criteria_select_by_name() {
        let ev = CompatEvent::new(
            "release_bundle_v2",
            "release_bundle_v2_started",
            json!({"release_bundle_name": "rb"}),
        );
        let none = RepoFacts::default();
        assert!(matches(&sub(json!({"anyReleaseBundle": true})), &ev, &none));
        assert!(matches(
            &sub(json!({"selectedReleaseBundles": ["rb"]})),
            &ev,
            &none
        ));
        assert!(!matches(
            &sub(json!({"selectedReleaseBundles": ["x"]})),
            &ev,
            &none
        ));
    }

    #[test]
    fn other_domains_match_everything() {
        let ev = CompatEvent::new("user", "locked", json!({"user": "u"}));
        assert!(matches(&sub(json!({})), &ev, &RepoFacts::default()));
        assert!(matches(&sub(Value::Null), &ev, &RepoFacts::default()));
    }

    #[test]
    fn payload_data_adds_user_context_once() {
        let actor = UserContext {
            id: "admin".into(),
            is_token: false,
            realm: "internal".into(),
        };
        let ev = deployed("a", "f").actor(actor.clone());
        assert_eq!(
            ev.payload_data()["user_context"],
            json!({"id": "admin", "is_token": false, "realm": "internal"})
        );
        let kept = CompatEvent::new("artifact", "deployed", json!({"user_context": {"id": "x"}}))
            .actor(actor.clone());
        assert_eq!(kept.payload_data()["user_context"], json!({"id": "x"}));
        let null = CompatEvent::new("user", "locked", Value::Null).actor(actor);
        assert_eq!(null.payload_data()["user_context"]["id"], "admin");
        let scalar = CompatEvent::new("user", "locked", json!(3));
        assert_eq!(scalar.payload_data(), json!(3));
    }

    #[test]
    fn staging_counts_as_local() {
        assert_eq!(class_of("staging"), "local");
        assert_eq!(class_of("remote"), "remote");
    }

    async fn insert_sub(db: &StorePool, key: &str, enabled: bool, types: &[&str], criteria: Value) {
        let doc = json!({"key": key, "event_filter": {"domain": "artifact", "event_types": types, "criteria": criteria}});
        arsenal_store::query(
            "INSERT INTO compat_event_subscriptions (key, domain, event_types, enabled, document) \
             VALUES ($1, 'artifact', $2, $3, $4)",
        )
        .bind(key)
        .bind(types.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .bind(enabled)
        .bind(doc)
        .execute(db)
        .await
        .unwrap();
    }

    async fn queued(db: &StorePool, key: &str) -> Vec<(String, Value)> {
        arsenal_store::query_as(
            "SELECT event_type, data FROM compat_event_deliveries WHERE subscription_key = $1 ORDER BY id",
        )
        .bind(key)
        .fetch_all(db)
        .await
        .unwrap()
    }

    /// Only enabled subscriptions whose type and criteria match get a queue
    /// row, carrying the delivered `data`.
    #[tokio::test]
    async fn emit_queues_one_delivery_per_matching_enabled_subscription() {
        let Some(db) = crate::testing::try_pool_with(2).await else {
            return;
        };
        let tag = Uuid::new_v4().simple().to_string();
        let repo = format!("ev-{tag}");
        let on = format!("on-{tag}");
        let off = format!("off-{tag}");
        let other_type = format!("type-{tag}");
        let other_repo = format!("repo-{tag}");
        let crit = json!({"repoKeys": [repo]});
        insert_sub(&db, &on, true, &["deployed"], crit.clone()).await;
        insert_sub(&db, &off, false, &["deployed"], crit.clone()).await;
        insert_sub(&db, &other_type, true, &["deleted"], crit).await;
        insert_sub(
            &db,
            &other_repo,
            true,
            &["deployed"],
            json!({"repoKeys": ["elsewhere"]}),
        )
        .await;

        let ev = deployed(&repo, "a/b.bin").actor(UserContext {
            id: "admin".into(),
            is_token: false,
            realm: "internal".into(),
        });
        // Other subscriptions in a shared database may match as well, so
        // assert on this test's keys only.
        assert!(emit_to(&db, &ev).await.unwrap() >= 1);

        let rows = queued(&db, &on).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "deployed");
        assert_eq!(rows[0].1["path"], "a/b.bin");
        assert_eq!(rows[0].1["user_context"]["id"], "admin");
        for k in [&off, &other_type, &other_repo] {
            assert!(queued(&db, k).await.is_empty(), "{k} must not be queued");
        }

        // A domain nobody subscribes to queues nothing.
        let none = CompatEvent::new(&format!("nodomain-{tag}"), "x", json!({}));
        assert_eq!(emit_to(&db, &none).await.unwrap(), 0);

        arsenal_store::query("DELETE FROM compat_event_subscriptions WHERE key = ANY($1)")
            .bind(vec![on, off, other_type, other_repo])
            .execute(&db)
            .await
            .unwrap();
    }
}
