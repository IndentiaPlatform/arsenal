use super::{
    db::{digest, literal, ApiResult, Db, Row},
    files::{valid_path, valid_repo},
    json, Code, Extension, Identity, Json, State, Value,
};
use axum::extract::{Path, Query};
use serde::Deserialize;
use std::collections::BTreeMap;
use uuid::Uuid;

fn template(kind: &str, issue: Option<&str>) -> ApiResult<&'static str> {
    if issue.is_some_and(|s| {
        s.trim() != s || s.is_empty() || s.len() > 256 || s.chars().any(char::is_control)
    }) {
        return Err(Code::BAD_REQUEST);
    }
    macro_rules! query {
        ($name:literal) => {
            include_str!(concat!(
                "../../src/api/handlers/supply_chain/",
                $name,
                ".rq"
            ))
        };
    }
    match kind {
        "applications" => Ok(query!("applications")),
        "licenses" if issue.is_none() => Ok(query!("licenses")),
        "rejected" if issue.is_none() => Ok(query!("rejected")),
        "rebuilds" => Ok(query!("rebuilds")),
        "suppliers" => Ok(query!("suppliers")),
        _ => Err(Code::BAD_REQUEST),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Options {
    issue: Option<String>,
}
pub(super) async fn report(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path((revision, kind)): Path<(String, String)>,
    Query(options): Query<Options>,
) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if !digest(&revision) {
        return Err(Code::BAD_REQUEST);
    }
    let source = template(&kind, options.issue.as_deref())?;
    let ns = &db.ns;
    let graph = format!("<{ns}graph/{revision}>");
    let filter = options
        .issue
        .map(|i| format!(" FILTER (?issue = {})", literal(&i)))
        .unwrap_or_default();
    let stamps=db.select(&format!("SELECT ?time WHERE {{ GRAPH <{ns}snapshots> {{ {graph} a:revision \"{revision}\" }} GRAPH {graph} {{ ?s a:capturedAt ?time }} }}")).await?;
    let time = stamps
        .first()
        .and_then(|r| r.get("time"))
        .ok_or(Code::NOT_FOUND)?;
    let mut rows = db
        .select(&source.replace("$graph", &graph).replace("$filter", &filter))
        .await?;
    rows.sort();
    let result = if kind == "suppliers" {
        let mut groups: BTreeMap<String, Vec<Row>> = BTreeMap::new();
        for mut r in rows {
            groups
                .entry(r.remove("supplier").ok_or(Code::SERVICE_UNAVAILABLE)?)
                .or_default()
                .push(r);
        }
        let mut ranked = groups.into_iter().collect::<Vec<_>>();
        ranked.sort_by_key(|(_, rows)| std::cmp::Reverse(rows.len()));
        Value::Array(ranked.into_iter().map(|(supplier,evidence)|json!({"supplier":supplier,"risks":evidence.len(),"evidence":evidence})).collect())
    } else {
        json!(rows)
    };
    Ok(Json(
        json!({"capturedAt":time,"revision":revision,"rows":result}),
    ))
}

// Read-only indexes for the native workspace. Keep result payloads and
// imported scan records behind the individual, admin-only lookup.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    #[serde(default)]
    offset: u32,
}

pub(super) async fn list(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Query(page): Query<Page>,
) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let rows = db
        .select(&format!(
        "SELECT ?v WHERE {{ GRAPH <{}jobs> {{ ?s a:value ?v }} }} ORDER BY ?s LIMIT 26 OFFSET {}",
        db.ns, page.offset
    ))
        .await?;
    let more = rows.len() > 25;
    let items = rows
        .iter()
        .take(25)
        .map(|row| {
            let rec: Value = serde_json::from_str(row.get("v").ok_or(Code::SERVICE_UNAVAILABLE)?)
                .map_err(super::db::unavailable)?;
            let data = &rec["data"];
            Ok(
                json!({"id":rec["key"],"kind":data["task"]["kind"],"createdAt":data["createdAt"],
            "state":data["state"],"attempts":data["attempts"]}),
            )
        })
        .collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(json!({"items":items, "more":more})))
}

pub(super) async fn revisions(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Query(page): Query<Page>,
) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let rows = db.select(&format!(
        "SELECT DISTINCT ?revision WHERE {{ GRAPH <{}snapshots> {{ ?g a:revision ?revision }} }} ORDER BY ?revision LIMIT 26 OFFSET {}",
        db.ns, page.offset
    )).await?;
    let more = rows.len() > 25;
    let items = rows
        .iter()
        .take(25)
        .map(|r| {
            r.get("revision")
                .filter(|s| digest(s))
                .ok_or(Code::SERVICE_UNAVAILABLE)
        })
        .collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(json!({"items":items, "more":more})))
}

pub(super) async fn get_job(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let mut job = db
        .read("jobs", &id.to_string())
        .await?
        .ok_or(Code::NOT_FOUND)?;
    Ok(Json(job["data"].take()))
}

fn validate(task: &Value) -> ApiResult<()> {
    let object = task.as_object().ok_or(Code::BAD_REQUEST)?;
    let field = |k: &str| task[k].as_str().ok_or(Code::BAD_REQUEST);
    let kind = field("kind")?;
    if matches!(kind, "integrity" | "publish") {
        if object.len() != 4
            || !valid_repo(field("repository")?)
            || !valid_path(field("path")?)
            || !digest(field("sha256")?)
        {
            return Err(Code::BAD_REQUEST);
        }
    } else {
        let issue = object.get("issue").map(|_| field("issue")).transpose()?;
        if object.len() != 2 + usize::from(issue.is_some()) || !digest(field("revision")?) {
            return Err(Code::BAD_REQUEST);
        }
        template(kind, issue)?;
    }
    Ok(())
}
pub(super) async fn enqueue(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Json(task): Json<Value>,
) -> ApiResult<(Code, Json<Value>)> {
    user.require_admin()?;
    validate(&task)?;
    let id = Uuid::new_v4().to_string();
    let data = json!({"state":"pending","attempts":0,"createdAt":chrono::Utc::now().timestamp_millis(),"task":task});
    db.write("jobs", &id, None, &data).await?;
    Ok((Code::ACCEPTED, Json(json!({"id":id}))))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allowlisted_jobs() {
        assert!(validate(&json!({"kind":"applications","revision":"a".repeat(64)})).is_ok());
        assert!(validate(&json!({"kind":"scan","source":true})).is_err());
        assert!(
            validate(&json!({"kind":"licenses","issue":"extra","revision":"a".repeat(64)}))
                .is_err()
        );
        assert!(validate(&json!({"kind":"integrity","repository":"libs","path":"../private","sha256":"a".repeat(64)})).is_err());
    }
}
