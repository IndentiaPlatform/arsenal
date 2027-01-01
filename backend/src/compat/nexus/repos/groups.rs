//! Group members (N2.2, REQ-NEXUS-REPOS-020, 021, 022) over the native
//! `virtual_repo_members` table: the position in `memberNames` is the native
//! `priority`, so the native virtual resolution serves the first member that
//! has a path, and a read returns the names in exactly the order sent.

use std::collections::{HashMap, HashSet, VecDeque};

use arsenal_store::StorePool;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::error::AppError;
use crate::models::repository::DELETING_PREFIX;

/// A member a group may hold, as the lookup found it.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: Uuid,
    pub name: String,
    pub format: String,
}

/// The member graph: group id → member ids, and the names of the groups.
#[derive(Debug, Default, Clone)]
pub struct Graph {
    pub members: HashMap<Uuid, Vec<Uuid>>,
    pub names: HashMap<Uuid, String>,
}

/// `group.memberNames` of a create/update body, duplicates dropped (the
/// oracle accepts them; a member is held once), order kept.
pub fn member_names(body: &Map<String, Value>) -> Vec<String> {
    let mut seen = HashSet::new();
    body.get("group")
        .and_then(|g| g.get("memberNames"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|n| seen.insert(n.to_string()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The error of a member that would make `group` contain itself, directly
/// or through nested groups: `Group '<x>' has a member repository '<group>'
/// and cannot be added to this list.`, x being the group that holds
/// `group` (itself when direct).
pub fn cycle_error(
    group_id: Uuid,
    group_name: &str,
    member: &Candidate,
    graph: &Graph,
) -> Option<String> {
    let msg = |x: &str| {
        format!(
            "Group '{x}' has a member repository '{group_name}' and cannot be added to this list."
        )
    };
    if member.id == group_id {
        return Some(msg(group_name));
    }
    let mut seen = HashSet::from([member.id]);
    let mut queue = VecDeque::from([member.id]);
    while let Some(node) = queue.pop_front() {
        for child in graph.members.get(&node).into_iter().flatten() {
            if *child == group_id {
                let x = graph.names.get(&node).map_or(member.name.as_str(), |s| s);
                return Some(msg(x));
            }
            if seen.insert(*child) {
                queue.push_back(*child);
            }
        }
    }
    None
}

/// Every refusal of `members` for the group `group_name` of `format`
/// (`group_id` is `None` on create): unknown names, other formats, and on
/// update self-containment.
pub fn member_errors(
    group_id: Option<Uuid>,
    group_name: &str,
    format: &str,
    names: &[String],
    found: &HashMap<String, Candidate>,
    graph: &Graph,
) -> Vec<String> {
    let mut out = Vec::new();
    for n in names {
        let Some(c) = found.get(n) else {
            out.push(format!("Member repository does not exist: {n}"));
            continue;
        };
        if c.format != format {
            out.push(format!(
                "Member repository format does not match group repository format: {n}"
            ));
            continue;
        }
        if let Some(e) = group_id.and_then(|g| cycle_error(g, group_name, c, graph)) {
            out.push(e);
        }
    }
    out
}

fn db_err(e: arsenal_store::Error) -> NexusError {
    AppError::Database(e.to_string()).into()
}

/// The live repositories named in `names` with their Nexus format.
async fn candidates(
    db: &StorePool,
    names: &[String],
) -> Result<HashMap<String, Candidate>, arsenal_store::Error> {
    let rows: Vec<(
        Uuid,
        String,
        Option<String>,
        crate::models::repository::RepositoryFormat,
    )> = arsenal_store::query_as(
        "SELECT r.id, r.key, c.nexus_format, r.format FROM repositories r \
             LEFT JOIN nexus_repo_config c ON c.repository_id = r.id \
             WHERE r.key = ANY($1) AND NOT starts_with(r.key, $2)",
    )
    .bind(names)
    .bind(DELETING_PREFIX)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, nexus, native)| {
            let format = nexus.unwrap_or_else(|| super::formats::of_native(&native).to_string());
            (name.clone(), Candidate { id, name, format })
        })
        .collect())
}

/// The whole member graph.
async fn graph(db: &StorePool) -> Result<Graph, arsenal_store::Error> {
    let rows: Vec<(Uuid, String, Uuid)> = arsenal_store::query_as(
        "SELECT v.virtual_repo_id, g.key, v.member_repo_id FROM virtual_repo_members v \
         JOIN repositories g ON g.id = v.virtual_repo_id ORDER BY v.priority",
    )
    .fetch_all(db)
    .await?;
    let mut out = Graph::default();
    for (g, name, m) in rows {
        out.members.entry(g).or_default().push(m);
        out.names.insert(g, name);
    }
    Ok(out)
}

/// Validate the members of a create/update body and return their ids in
/// order. The errors are one `[{id, message}]` array on
/// `<arg>.group.memberNames`.
pub async fn resolve(
    db: &StorePool,
    arg: &str,
    group_id: Option<Uuid>,
    group_name: &str,
    format: &str,
    body: &Map<String, Value>,
) -> NexusResult<Vec<Uuid>> {
    let names = member_names(body);
    let found = candidates(db, &names).await.map_err(db_err)?;
    let g = if group_id.is_some() {
        graph(db).await.map_err(db_err)?
    } else {
        Graph::default()
    };
    let errors = member_errors(group_id, group_name, format, &names, &found, &g);
    if !errors.is_empty() {
        let id = format!("{arg}.group.memberNames");
        return Err(NexusError::validation(
            errors.into_iter().map(|m| (id.clone(), m)),
        ));
    }
    Ok(names.iter().map(|n| found[n].id).collect())
}

/// Store `members` as the group's native members, position = priority.
pub async fn store(state: &SharedState, group_id: Uuid, members: &[Uuid]) -> NexusResult<()> {
    let desired: Vec<(Uuid, i32)> = members
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i32::try_from(i).unwrap_or(i32::MAX)))
        .collect();
    state
        .create_repository_service()
        .set_virtual_members(group_id, &desired)
        .await?;
    Ok(())
}

/// The member names of `group` (or of every group), in order; members
/// being deleted are already gone.
pub async fn names(
    db: &StorePool,
    group: Option<Uuid>,
) -> Result<HashMap<Uuid, Vec<String>>, arsenal_store::Error> {
    let rows: Vec<(Uuid, String)> = arsenal_store::query_as(
        "SELECT v.virtual_repo_id, m.key FROM virtual_repo_members v \
         JOIN repositories m ON m.id = v.member_repo_id \
         WHERE ($1::uuid IS NULL OR v.virtual_repo_id = $1) AND NOT starts_with(m.key, $2) \
         ORDER BY v.virtual_repo_id, v.priority, m.key",
    )
    .bind(group)
    .bind(DELETING_PREFIX)
    .fetch_all(db)
    .await?;
    let mut out: HashMap<Uuid, Vec<String>> = HashMap::new();
    for (g, m) in rows {
        out.entry(g).or_default().push(m);
    }
    Ok(out)
}

/// Put the stored member order into a group document.
pub fn with_members(doc: &mut Map<String, Value>, members: &[String]) {
    let group = doc
        .entry("group")
        .or_insert_with(|| Value::Object(Map::new()));
    if !group.is_object() {
        *group = Value::Object(Map::new());
    }
    if let Some(g) = group.as_object_mut() {
        g.insert(
            "memberNames".into(),
            Value::Array(members.iter().cloned().map(Value::String).collect()),
        );
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cand(id: Uuid, name: &str, format: &str) -> Candidate {
        Candidate {
            id,
            name: name.into(),
            format: format.into(),
        }
    }

    #[test]
    fn member_names_keep_order_and_drop_duplicates() {
        let b = json!({"group": {"memberNames": ["c", "a", "c", "b"]}});
        assert_eq!(member_names(b.as_object().unwrap()), ["c", "a", "b"]);
        assert!(member_names(&Map::new()).is_empty());
    }

    #[test]
    fn unknown_and_foreign_members() {
        let h = Uuid::new_v4();
        let m = Uuid::new_v4();
        let found = HashMap::from([
            ("h".to_string(), cand(h, "h", "raw")),
            ("m".to_string(), cand(m, "m", "maven2")),
        ]);
        let names = ["none".to_string(), "m".into(), "h".into()];
        let e = member_errors(None, "g", "raw", &names, &found, &Graph::default());
        assert_eq!(
            e,
            [
                "Member repository does not exist: none",
                "Member repository format does not match group repository format: m"
            ]
        );
    }

    #[test]
    fn self_containment_direct_and_nested() {
        let g = Uuid::new_v4();
        let g2 = Uuid::new_v4();
        let h = Uuid::new_v4();
        let graph = Graph {
            members: HashMap::from([(g, vec![h]), (g2, vec![g])]),
            names: HashMap::from([(g, "g".into()), (g2, "g2".into())]),
        };
        assert_eq!(
            cycle_error(g, "g", &cand(g, "g", "raw"), &graph).unwrap(),
            "Group 'g' has a member repository 'g' and cannot be added to this list."
        );
        assert_eq!(
            cycle_error(g, "g", &cand(g2, "g2", "raw"), &graph).unwrap(),
            "Group 'g2' has a member repository 'g' and cannot be added to this list."
        );
        assert!(cycle_error(g, "g", &cand(h, "h", "raw"), &graph).is_none());
        // on create there is no id yet: no cycle check
        let found = HashMap::from([("g2".to_string(), cand(g2, "g2", "raw"))]);
        assert!(member_errors(None, "g", "raw", &["g2".into()], &found, &graph).is_empty());
        assert_eq!(
            member_errors(Some(g), "g", "raw", &["g2".into()], &found, &graph).len(),
            1
        );
    }

    #[test]
    fn stored_order_replaces_the_document_list() {
        let mut doc = json!({"group": {"memberNames": ["x"]}})
            .as_object()
            .unwrap()
            .clone();
        with_members(&mut doc, &["b".into(), "a".into()]);
        assert_eq!(doc["group"]["memberNames"], json!(["b", "a"]));
        let mut empty = Map::new();
        with_members(&mut empty, &[]);
        assert_eq!(empty["group"]["memberNames"], json!([]));
    }
}
