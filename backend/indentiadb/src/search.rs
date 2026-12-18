use super::{
    db::{literal, unavailable, ApiResult, Db},
    files::{metadata, valid_path, valid_repo, visible},
    json, Code, Extension, HeaderMap, Identity, Json, State, Value,
};
use axum::extract::Query;
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Quick {
    repository: Option<String>,
    q: Option<String>,
    limit: Option<i64>,
}
#[derive(Deserialize)]
pub(super) struct Artifact {
    repos: Option<String>,
    name: String,
}

pub(super) async fn quick(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Query(q): Query<Quick>,
) -> ApiResult<Json<Value>> {
    let scoped = q.repository.is_some();
    let limit = q.limit.unwrap_or(10);
    let term = q.q.unwrap_or_default();
    if term.is_empty() || (!scoped && limit == 0) {
        return Ok(Json(if scoped {
            json!({"items":[]})
        } else {
            json!({"results":[]})
        }));
    }
    let rows = find(&db, &user, &term, q.repository.map(|s| vec![s]), false).await?;
    if scoped {
        if rows.len() > 100 {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        return Ok(Json(
            json!({"items":rows.iter().map(metadata).collect::<Vec<_>>()}),
        ));
    }
    let results=rows.iter().take(limit.clamp(1,50) as usize).map(|r|{
        let path=r["path"].as_str().unwrap_or_default();
        json!({"id":r["id"],"type":"artifact","name":r["name"].as_str().unwrap_or_else(||path.rsplit('/').next().unwrap_or(path)),
            "path":path,"repository_key":r["repository"],"size_bytes":r["size"],"format":r["format"].as_str().unwrap_or("generic"),
            "version":r["version"],"created_at":r["createdAt"],"quarantine_status":r["quarantine"]})
    }).collect::<Vec<_>>();
    Ok(Json(json!({"results":results})))
}

pub(super) async fn artifact(
    State(db): State<Db>,
    Extension(user): Extension<Identity>,
    Query(q): Query<Artifact>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let info = headers.get("x-result-detail").is_some_and(|s| s == "info");
    let repos = q.repos.map(|s| s.split(',').map(String::from).collect());
    let rows = find(&db, &user, &q.name, repos, true).await?;
    let results=rows.iter().map(|r|{
        let repo=r["repository"].as_str().unwrap_or_default();
        let path=r["path"].as_str().unwrap_or_default();
        let encoded=path.split('/').map(urlencoding::encode).collect::<Vec<_>>().join("/");
        let uri=format!("/artifactory/api/storage/{repo}/{encoded}");
        if info{json!({"uri":uri,"repo":repo,"path":format!("/{path}"),"size":r["size"].to_string(),
            "sha256":r["sha256"],"quarantine":r["quarantine"],"downloadable":visible(r),
            "created":r["createdAt"],"lastModified":r["createdAt"],"downloadUri":format!("/artifactory/{repo}/{encoded}")})}
        else {json!({"uri":uri})}
    }).collect::<Vec<_>>();
    Ok(Json(json!({"results":results})))
}

fn near(a: &[u8], b: &[u8]) -> bool {
    if a.len() > b.len() {
        return near(b, a);
    }
    if b.len() - a.len() > 1 {
        return false;
    }
    let common = a.iter().zip(b).take_while(|(l, r)| l == r).count();
    common == a.len() || a[common + usize::from(a.len() == b.len())..] == b[common + 1..]
}

async fn find(
    db: &Db,
    user: &Identity,
    term: &str,
    requested: Option<Vec<String>>,
    web: bool,
) -> ApiResult<Vec<Value>> {
    if !valid_path(term) || term.len() > 512 || (web && term.contains('/')) {
        return Err(Code::BAD_REQUEST);
    }
    let scoped = !web && requested.is_some();
    let allowed = if let Some(repos) = requested {
        for repo in &repos {
            if !valid_repo(repo) {
                return Err(Code::BAD_REQUEST);
            }
            if !user.allows(repo, "read") {
                return Err(Code::FORBIDDEN);
            }
        }
        Some(repos)
    } else if user.admin {
        None
    } else {
        Some(
            user.grants
                .iter()
                .filter(|g| user.allows(&g.repository, "read"))
                .map(|g| g.repository.clone())
                .collect(),
        )
    };
    let scope = if let Some(repos) = &allowed {
        if repos.is_empty() {
            return Ok(vec![]);
        }
        format!(
            "?repo IN ({}) && ",
            repos
                .iter()
                .map(|s| literal(s))
                .collect::<Vec<_>>()
                .join(",")
        )
    } else {
        String::new()
    };
    let term = term.to_lowercase();
    let fuzzy =
        !web && (4..=32).contains(&term.len()) && term.bytes().all(|b| b.is_ascii_alphanumeric());
    let contains = |s: &str| format!("CONTAINS(LCASE(?path), {})", literal(s));
    let filter = if web {
        contains(
            term.split(['*', '?'])
                .max_by_key(|s| s.len())
                .unwrap_or_default(),
        )
    } else if fuzzy {
        let (l, r) = term.split_at(term.len() / 2);
        format!("{} || {}", contains(l), contains(r))
    } else {
        format!("{} || ?sha = {}", contains(&term), literal(&term))
    };
    let glob = if web {
        let escaped = regex::escape(&term)
            .replace(r"\*", ".*")
            .replace(r"\?", ".");
        Some(regex::Regex::new(&format!("^{escaped}$")).map_err(|_| Code::BAD_REQUEST)?)
    } else {
        None
    };
    let ns = &db.ns;
    let props = "?s a:repository ?repo ; a:path ?path ; a:sha256 ?sha ;";
    let pred = format!("FILTER ({scope}({filter}))");
    let mut sources = format!("{{ GRAPH <{ns}objects> {{ {props} a:value ?v . {pred} }} }}");
    if let Some(c) = &db.catalog {
        db.ready().await?;
        sources.push_str(&format!(" UNION {{ GRAPH <{ns}catalog/{c}> {{ {props} a:record ?record . {pred} }} FILTER NOT EXISTS {{ GRAPH <{ns}objects> {{ ?other a:repository ?repo ; a:path ?path }} }} }}"));
    }
    let rows = db
        .select(&format!(
            "SELECT ?repo ?path ?sha ?v ?record WHERE {{ {sources} }} LIMIT 4097"
        ))
        .await?;
    if rows.len() > 4096 {
        return Err(Code::UNPROCESSABLE_ENTITY);
    }
    let mut results = vec![];
    for hit in rows {
        let field = |key: &str| hit.get(key).ok_or(Code::SERVICE_UNAVAILABLE);
        let repo = field("repo")?;
        let path = field("path")?;
        let row: Value = if let Some(raw) = hit.get("v") {
            let value: Value = serde_json::from_str(raw).map_err(unavailable)?;
            if value["key"] != format!("{repo}/{path}") {
                return Err(Code::SERVICE_UNAVAILABLE);
            }
            value["data"].clone()
        } else {
            serde_json::from_str(field("record")?).map_err(unavailable)?
        };
        if row["path"] != path.as_str()
            || row["repository"] != repo.as_str()
            || row["sha256"] != field("sha")?.as_str()
            || !valid_repo(repo)
            || !valid_path(path)
        {
            return Err(Code::SERVICE_UNAVAILABLE);
        }
        if !user.allows(repo, "read") || allowed.as_ref().is_some_and(|v| !v.contains(repo)) {
            continue;
        }
        if !(visible(&row) || user.admin && !scoped && row["quarantine"] == "rejected") {
            continue;
        }
        let lower = path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or_default();
        let rank = if let Some(glob) = &glob {
            if !glob.is_match(name) {
                continue;
            }
            0
        } else if name == term || row["sha256"] == term {
            0
        } else if lower.contains(&term) {
            1
        } else if fuzzy
            && name
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|s| near(term.as_bytes(), s.as_bytes()))
        {
            2
        } else {
            continue;
        };
        results.push(((rank, repo.clone(), path.clone()), row));
    }
    results.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(results.into_iter().map(|(_, v)| v).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_edit() {
        for value in ["log4j", "log4k", "logj", "log44j"] {
            assert!(super::near(b"log4j", value.as_bytes()))
        }
        assert!(!super::near(b"log4j", b"log5k"));
    }
}
