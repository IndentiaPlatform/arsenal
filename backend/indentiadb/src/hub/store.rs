//! Small record helpers over the IndentiaDB key/value graphs.
//!
//! Every hub record keeps `repository`, `path` and `sha256` fields because the
//! generic `Db::write` helper indexes those three facets for every table.
use super::super::db::{digest, literal, sha, unavailable, ApiResult, Db};
use super::super::Code;
use serde_json::{json, Value};

pub(super) async fn load(db: &Db, table: &str, key: &str) -> ApiResult<Option<(String, Value)>> {
    let g = format!("{}{table}", db.ns);
    let rows = db
        .select(&format!(
            "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{g}/{}> a:value ?v }} }} LIMIT 2",
            sha(key)
        ))
        .await?;
    if rows.len() > 1 {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    let Some(raw) = rows.first().and_then(|r| r.get("v")) else {
        return Ok(None);
    };
    let rec: Value = serde_json::from_str(raw).map_err(unavailable)?;
    if rec["key"] != key || !rec["version"].is_string() {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    Ok(Some((raw.clone(), rec["data"].clone())))
}

pub(super) async fn list(db: &Db, table: &str) -> ApiResult<Vec<(String, Value)>> {
    let g = format!("{}{table}", db.ns);
    let rows = db
        .select(&format!(
            "SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s a:value ?v }} }} LIMIT 2001"
        ))
        .await?;
    if rows.len() > 2000 {
        return Err(Code::PAYLOAD_TOO_LARGE);
    }
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let raw = row.get("v").ok_or(Code::SERVICE_UNAVAILABLE)?;
        let rec: Value = serde_json::from_str(raw).map_err(unavailable)?;
        let key = rec["key"]
            .as_str()
            .ok_or(Code::SERVICE_UNAVAILABLE)?
            .to_string();
        out.push((key, rec["data"].clone()));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

pub(super) async fn save(db: &Db, table: &str, key: &str, data: &Value) -> ApiResult<()> {
    let mut data = data.clone();
    let obj = data.as_object_mut().ok_or(Code::INTERNAL_SERVER_ERROR)?;
    if obj.get("repository").is_none_or(Value::is_null) {
        obj.insert("repository".into(), json!(""));
    }
    if obj.get("path").is_none_or(Value::is_null) {
        obj.insert("path".into(), json!(key));
    }
    if obj.get("sha256").is_none_or(Value::is_null) {
        obj.insert("sha256".into(), json!(sha(key)));
    }
    if !obj["sha256"].as_str().is_some_and(digest) {
        obj.insert("sha256".into(), json!(sha(key)));
    }
    let before = load(db, table, key).await?.map(|(raw, _)| raw);
    db.write(table, key, before.as_deref(), &data).await
}

pub(super) async fn update<F>(db: &Db, table: &str, key: &str, f: F) -> ApiResult<Value>
where
    F: FnOnce(Option<Value>) -> ApiResult<Value>,
{
    let (raw, old) = match load(db, table, key).await? {
        Some((raw, data)) => (Some(raw), Some(data)),
        None => (None, None),
    };
    let mut data = f(old)?;
    let obj = data.as_object_mut().ok_or(Code::INTERNAL_SERVER_ERROR)?;
    if obj.get("repository").is_none_or(Value::is_null) {
        obj.insert("repository".into(), json!(""));
    }
    if obj.get("path").is_none_or(Value::is_null) {
        obj.insert("path".into(), json!(key));
    }
    if obj.get("sha256").is_none_or(Value::is_null) {
        obj.insert("sha256".into(), json!(sha(key)));
    }
    if !obj["sha256"].as_str().is_some_and(digest) {
        obj.insert("sha256".into(), json!(sha(key)));
    }
    db.write(table, key, raw.as_deref(), &data).await?;
    Ok(data)
}

pub(super) async fn remove(db: &Db, table: &str, key: &str) -> ApiResult<bool> {
    let Some((raw, _)) = load(db, table, key).await? else {
        return Ok(false);
    };
    let g = format!("{}{table}", db.ns);
    let block = format!(
        "GRAPH <{g}> {{ <{g}/{}> a:value {} }}",
        sha(key),
        literal(&raw)
    );
    let result = db
        .post(
            "update",
            &format!("DELETE {{ {block} }} WHERE {{ {block} }}"),
        )
        .await?;
    if result["success"] != true {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    Ok(true)
}

pub(super) fn valid_part(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        && !s.starts_with('.')
        && !s.ends_with('.')
}

pub(super) fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}
