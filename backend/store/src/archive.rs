//! Archive objects are projected using trusted schema names. Data is always
//! supplied as one bound JSON value, including binary fields and arrays.
use crate::{Error, Result};
use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock};

type Schema = BTreeMap<String, BTreeMap<String, String>>;
pub(crate) static SCHEMA: LazyLock<Schema> =
    LazyLock::new(|| serde_json::from_str(include_str!("fields.json")).expect("registry schema"));
pub fn tables() -> impl Iterator<Item = &'static str> {
    SCHEMA.keys().map(String::as_str)
}
fn nested(ty: &str) -> bool {
    ty.starts_with('_') || matches!(ty, "json" | "jsonb")
}
// Reject implicit conversions in the working view. In particular a numeric
// string in a counter and a scalar in a permissions array are not valid input.
pub(crate) fn accepts(ty: &str, value: &Value) -> bool {
    if value.is_null() {
        return true;
    }
    if let Some(element) = ty.strip_prefix('_') {
        return value
            .as_array()
            .is_some_and(|items| items.iter().all(|item| accepts(element, item)));
    }
    match ty {
        "json" | "jsonb" => true,
        "int2" => value.as_i64().is_some_and(|n| i16::try_from(n).is_ok()),
        "int4" => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
        "int8" => value.is_i64(),
        "float8" | "numeric" => value.is_number(),
        "bool" => value.is_boolean(),
        "uuid" => value
            .as_str()
            .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok()),
        "date" => value
            .as_str()
            .is_some_and(|s| s.parse::<chrono::NaiveDate>().is_ok()),
        "time" => value
            .as_str()
            .is_some_and(|s| s.parse::<chrono::NaiveTime>().is_ok()),
        // Text, enum labels, timestamps and hex-encoded binary values.
        // The latter two have additional validation during import.
        _ => value.is_string(),
    }
}
pub fn project(table: &str) -> Result<String> {
    let fields = SCHEMA
        .get(table)
        .ok_or_else(|| Error::invalid("archive table"))?;
    let parts = fields
        .iter()
        .map(|(name, ty)| {
            let raw = format!("t.\"{name}\"");
            let exp = match ty.as_str() {
                "bool" => format!("json(CASE {raw} WHEN 1 THEN 'true' WHEN 0 THEN 'false' END)"),
                "bytea" => format!("CASE WHEN {raw} IS NOT NULL THEN '\\x'||lower(hex({raw})) END"),
                ty if nested(ty) => format!("json({raw})"),
                _ => raw,
            };
            format!("'{name}',{exp}")
        })
        .collect::<Vec<_>>();
    Ok(format!("json_object({})", parts.join(",")))
}
pub(crate) fn expand(sql: &str) -> String {
    if !sql.contains("row_to_json(t)") {
        return sql.to_string();
    }
    static TABLE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\bFROM\s+([a-z_]\w*)\s+t\b").unwrap());
    if let Some(fields) = TABLE.captures(sql).and_then(|c| project(&c[1]).ok()) {
        return sql.replace("row_to_json(t)", &fields);
    }
    sql.to_string()
}
pub fn insert(table: &str, row: &Value, skip_conflicts: bool) -> Result<String> {
    let fields = SCHEMA
        .get(table)
        .ok_or_else(|| Error::invalid("archive table"))?;
    let object = row
        .as_object()
        .ok_or_else(|| Error::invalid("archive row"))?;
    if object.keys().any(|k| !fields.contains_key(k)) {
        return Err(Error::invalid("unknown archive field"));
    }
    let mut names = vec![];
    let mut values = vec![];
    for (name, ty) in fields {
        let Some(value) = object.get(name) else {
            continue;
        };
        names.push(format!("\"{name}\""));
        let raw = format!("json_extract(?1,'$.{name}')");
        let expr = if value.is_null() {
            "NULLIF(?1,?1)".to_string()
        } else if ty == "bytea" {
            let hex = value
                .as_str()
                .and_then(|s| s.strip_prefix("\\x"))
                .ok_or_else(|| Error::invalid("archive bytes"))?;
            if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::invalid("archive bytes"));
            }
            format!("unhex(substr({raw},3))")
        } else if nested(ty) {
            format!("?1->'$.{name}'")
        } else {
            raw
        };
        values.push(expr);
    }
    if names.is_empty() {
        return Err(Error::invalid("empty archive row"));
    }
    let conflict = if skip_conflicts {
        " ON CONFLICT DO NOTHING"
    } else {
        ""
    };
    Ok(format!(
        "INSERT INTO \"{table}\" ({}) VALUES ({}){conflict}",
        names.join(","),
        values.join(",")
    ))
}

/// Import into a new tenant, never overwrite a registry. SQL is emitted
/// for an operator's source-side snapshot, never executed by this crate.
pub async fn import<R: std::io::BufRead>(url: &str, tenant: &str, reader: R) -> Result<usize> {
    let remote = crate::graph::Remote::new(url, tenant, None)?;
    crate::view::restore(&remote, reader).await
}
pub fn source_query() -> String {
    let mut sql=String::from("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;\nSET LOCAL TIME ZONE 'UTC';\nSET LOCAL bytea_output = 'hex';\nSET LOCAL row_security = off;\nSELECT '{\"arsenal\":1}';\n");
    for table in tables().filter(|t| *t != "migration_sync_history") {
        sql.push_str(&format!("SELECT json_build_object('table','{table}','row',row_to_json(t)) FROM public.\"{table}\" t;\nSELECT json_build_object('table','{table}','count',count(*)) FROM public.\"{table}\";\n"));
    }
    sql.push_str("SELECT '{\"end\":true}';\nCOMMIT;\n");
    sql
}
