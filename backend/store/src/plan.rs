//! Translate the registry's parameterized statements to the transient evaluator.
//! Literal contents are protected before applying any syntax rewrites.
use crate::{Cell, Error, Result};
use chrono::{SecondsFormat, Utc};
use regex::Regex;
use rusqlite::{functions::FunctionFlags, Connection};
use std::sync::{Arc, LazyLock, Mutex};
type Events = Arc<Mutex<Vec<(String, String)>>>;
fn timestamp(t: chrono::DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, true)
}
pub fn register(c: &Connection, events: Events) -> Result<()> {
    let raw = FunctionFlags::SQLITE_UTF8;
    let fixed = raw | FunctionFlags::SQLITE_DETERMINISTIC;
    for (name, normalize) in [
        ("ak_strip_url_userinfo", false),
        ("ak_normalize_upstream_url", true),
    ] {
        c.create_scalar_function(name, 1, fixed, move |ctx| {
            Ok(ctx.get::<Option<String>>(0)?.map(|s| {
                if normalize {
                    crate::url::normalize_upstream_url(&s)
                } else {
                    crate::url::strip_url_userinfo_textual(&s).0
                }
            }))
        })?;
    }
    c.create_scalar_function("registry_rpm_root", 2, fixed, |ctx| {
        let path = ctx.get::<String>(0)?;
        let depth = ctx.get::<u32>(1)? as usize;
        Ok(path.split('/').take(depth).collect::<Vec<_>>().join("/"))
    })?;
    c.create_scalar_function("registry_rpm_valid", 2, fixed, |ctx| {
        let path = ctx.get::<String>(0)?;
        let depth = ctx.get::<u32>(1)? as usize;
        let mut parts = path.split('/');
        let numbered = parts
            .next()
            .and_then(|s| s.strip_prefix('@'))
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
        static BAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)%(?:2e|2f|5c)").unwrap());
        Ok(!numbered
            && path.len() <= 2048
            && !path.contains('\\')
            && !path.chars().any(char::is_control)
            && !BAD.is_match(&path)
            && path.split('/').count() > depth
            && path
                .split('/')
                .all(|s| !matches!(s, "" | "." | ".." | "repodata") && s.trim() == s))
    })?;
    c.create_scalar_function("registry_cidr_contains", 2, fixed, |ctx| {
        use std::net::IpAddr;
        let network = ctx.get::<Option<String>>(0)?.and_then(|s| {
            s.parse::<ipnet::IpNet>()
                .ok()
                .or_else(|| s.parse::<IpAddr>().ok().map(Into::into))
        });
        let client = ctx
            .get::<Option<String>>(1)?
            .and_then(|s| s.parse::<IpAddr>().ok());
        Ok(network
            .zip(client)
            .is_some_and(|(net, addr)| net.contains(&addr)))
    })?;
    c.create_scalar_function("clock_time", 0, raw, |_| Ok(timestamp(Utc::now())))?;
    c.create_scalar_function("gen_random_uuid", 0, raw, |_| {
        Ok(uuid::Uuid::new_v4().to_string())
    })?;
    c.create_scalar_function("regexp", 2, fixed, |ctx| {
        let Some(s) = ctx.get::<Option<String>>(1)? else {
            return Ok(None);
        };
        let Some(pattern) = ctx.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        crate::registry_pattern(&pattern)
            .map(|p| Some(p.is_match(&s)))
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))
    })?;
    c.create_scalar_function("registry_event", 2, raw, move |ctx| {
        events.lock().unwrap().push((ctx.get(0)?, ctx.get(1)?));
        Ok(1)
    })?;
    c.create_scalar_function("datetime_utc", 1, raw, |ctx| {
        let s = ctx.get::<String>(0)?;
        let t = chrono::NaiveTime::parse_from_str(s.trim_start_matches('+'), "%H:%M:%S")
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(timestamp(
            Utc::now() + t.signed_duration_since(chrono::NaiveTime::MIN),
        ))
    })?;
    c.create_scalar_function("finding_advisory_key", 2, fixed, |c| {
        Ok(c.get::<Option<String>>(0)?
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty())
            .or(c.get(1)?))
    })?;
    c.create_scalar_function("finding_component_key", 1, fixed, |c| {
        Ok(c.get::<Option<String>>(0)?
            .unwrap_or_default()
            .trim()
            .to_owned())
    })?;
    c.create_scalar_function("finding_severity_rank", 1, fixed, |c| {
        Ok(
            match c
                .get::<Option<String>>(0)?
                .unwrap_or_default()
                .to_lowercase()
                .as_str()
            {
                "critical" => 4,
                "high" => 3,
                "medium" => 2,
                "low" => 1,
                _ => 0,
            },
        )
    })?;
    c.create_scalar_function("split_part", 3, fixed, |ctx| {
        let v: String = ctx.get(0)?;
        let sep: String = ctx.get(1)?;
        let n: i64 = ctx.get(2)?;
        let p: Vec<_> = v.split(&sep).collect();
        Ok(p.get(if n < 0 {
            p.len().wrapping_add_signed(n as isize)
        } else {
            (n - 1) as usize
        })
        .unwrap_or(&"")
        .to_string())
    })?;
    c.create_scalar_function("reverse", 1, fixed, |c| {
        Ok(c.get::<Option<String>>(0)?
            .map(|s| s.chars().rev().collect::<String>()))
    })?;
    c.create_scalar_function("greatest", -1, fixed, |c| {
        let mut vals = (0..c.len())
            .map(|i| c.get::<Cell>(i))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        vals.retain(|v| v != &Cell::Null);
        Ok(vals
            .into_iter()
            .max_by(|a, b| match (a, b) {
                (Cell::Integer(a), Cell::Integer(b)) => a.cmp(b),
                (Cell::Text(a), Cell::Text(b)) => a.cmp(b),
                _ => std::cmp::Ordering::Equal,
            })
            .unwrap_or(Cell::Null))
    })?;
    c.create_scalar_function("strpos", 2, fixed, |c| {
        let v: String = c.get(0)?;
        let part: String = c.get(1)?;
        Ok(v.find(&part)
            .map(|p| v[..p].chars().count() + 1)
            .unwrap_or(0) as i64)
    })?;
    c.create_scalar_function("registry_match", 2, fixed, |c| {
        let v: String = c.get(0)?;
        let re = Regex::new(&c.get::<String>(1)?)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(re.find(&v).map(|m| m.as_str().to_string()))
    })?;
    c.create_scalar_function("starts_with", 2, fixed, |c| {
        Ok(c.get::<Option<String>>(0)?
            .zip(c.get::<Option<String>>(1)?)
            .map(|(s, p)| s.starts_with(&p)))
    })?;
    c.create_scalar_function("array_position", 2, fixed, |c| {
        let values = serde_json::from_str::<Vec<serde_json::Value>>(
            &c.get::<Option<String>>(0)?.unwrap_or_default(),
        )
        .unwrap_or_default();
        let target = c
            .get::<Option<String>>(1)?
            .map_or(serde_json::Value::Null, serde_json::Value::String);
        Ok(values
            .iter()
            .position(|s| s == &target)
            .map(|i| (i + 1) as i64))
    })?;
    c.create_scalar_function("array_remove", 2, fixed, |c| {
        let Some(input) = c.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        let mut values = serde_json::from_str::<Vec<serde_json::Value>>(&input)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        let target = c
            .get::<Option<String>>(1)?
            .map_or(serde_json::Value::Null, serde_json::Value::String);
        values.retain(|v| v != &target);
        Ok(Some(serde_json::json!(values).to_string()))
    })?;
    // Keep SQL NULL distinct from JSON null. Conda uses "string" for
    // metadata overrides and RPM distinguishes an object from a scalar.
    c.create_scalar_function("registry_json_type", 1, fixed, |c| {
        use rusqlite::types::ValueRef;
        use serde_json::Value;
        let kind = match c.get_raw(0) {
            ValueRef::Null => return Ok(None),
            ValueRef::Integer(_) | ValueRef::Real(_) => "number",
            ValueRef::Text(s) | ValueRef::Blob(s) => match serde_json::from_slice::<Value>(s)
                .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?
            {
                Value::Null => "null",
                Value::Bool(_) => "boolean",
                Value::Number(_) => "number",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object(_) => "object",
            },
        };
        Ok(Some(kind))
    })?;
    c.create_scalar_function("json_has", 2, fixed, |c| {
        let Some(input) = c.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        let field = c.get::<String>(1)?;
        let value = serde_json::from_str::<serde_json::Value>(&input)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(Some(
            value.get(&field).is_some()
                || value
                    .as_array()
                    .is_some_and(|a| a.iter().any(|e| e.as_str() == Some(field.as_str()))),
        ))
    })?;
    c.create_scalar_function("regexp_replace", -1, fixed, |c| {
        let Some(input) = c.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        let pattern = c.get::<String>(1)?;
        let repl = c.get::<String>(2)?;
        let flags = if c.len() > 3 {
            c.get::<String>(3)?
        } else {
            String::new()
        };
        let re = regex::RegexBuilder::new(&pattern)
            .case_insensitive(flags.contains('i'))
            .build()
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        let repl = repl.replace('\\', "$");
        Ok(Some(
            re.replacen(
                &input,
                if flags.contains('g') { 0 } else { 1 },
                repl.as_str(),
            )
            .into_owned(),
        ))
    })?;
    c.create_scalar_function("registry_matches", 4, fixed, |c| {
        let Some(terms) = c.get::<Option<String>>(3)? else {
            return Ok(true);
        };
        let mut fields = String::new();
        for i in 0..3 {
            fields.push_str(&c.get::<Option<String>>(i)?.unwrap_or_default());
            fields.push(' ');
        }
        let fields = fields.to_lowercase();
        Ok(!terms.is_empty()
            && terms.to_lowercase().split(" & ").all(|t| {
                let t = t.trim_end_matches(":*");
                !t.is_empty()
                    && fields
                        .char_indices()
                        .filter(|(i, _)| {
                            *i == 0
                                || !fields[..*i]
                                    .chars()
                                    .next_back()
                                    .is_some_and(char::is_alphanumeric)
                        })
                        .any(|(i, _)| fields[i..].starts_with(t))
            }))
    })?;
    c.create_scalar_function("registry_take", 2, fixed, |c| {
        let mut items = serde_json::from_str::<Vec<serde_json::Value>>(&c.get::<String>(0)?)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        items.truncate(c.get::<i64>(1)?.max(0) as usize);
        Ok(serde_json::json!(items).to_string())
    })?;
    c.create_scalar_function("registry_shift", 3, fixed, |c| {
        let Some(input) = c.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        let day = input.len() == 10;
        let t = if day {
            format!("{input}T00:00:00Z")
        } else {
            input
        };
        let t = t
            .parse::<chrono::DateTime<Utc>>()
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        let Some(amount) = c.get::<Option<f64>>(1)? else {
            return Ok(None);
        };
        let scale = match c.get::<String>(2)?.as_str() {
            "secs" => 1.,
            "mins" => 60.,
            "hours" => 3600.,
            "days" => 86400.,
            "weeks" => 604800.,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        let t = t
            .checked_add_signed(chrono::Duration::microseconds(
                (amount * scale * 1e6) as i64,
            ))
            .ok_or(rusqlite::Error::InvalidQuery)?;
        Ok(Some(if day {
            t.date_naive().to_string()
        } else {
            timestamp(t)
        }))
    })?;
    c.create_scalar_function("md5", 1, fixed, |c| {
        use md5::{Digest, Md5};
        Ok(c.get::<Option<String>>(0)?
            .map(|s| hex::encode(Md5::digest(s))))
    })?;
    c.create_scalar_function("power", 2, fixed, |c| {
        Ok(c.get::<f64>(0)?.powf(c.get::<f64>(1)?))
    })?;
    c.create_scalar_function("to_timestamp", 1, fixed, |c| {
        Ok(c.get::<Option<f64>>(0)?
            .and_then(|v| chrono::DateTime::from_timestamp_micros((v * 1e6) as i64))
            .map(timestamp))
    })?;
    c.create_scalar_function("to_char", 2, fixed, |c| {
        let Some(input) = c.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        let pattern = c
            .get::<String>(1)?
            .replace("YYYY", "%Y")
            .replace("MM", "%m")
            .replace("DD", "%d")
            .replace("HH24", "%H")
            .replace("MI", "%M")
            .replace("SS", "%S")
            .replace("US", "%6f")
            .replace('"', "");
        let t = input
            .parse::<chrono::DateTime<Utc>>()
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(Some(t.format(&pattern).to_string()))
    })?;
    c.create_scalar_function("array_replace", 3, fixed, |c| {
        let Some(input) = c.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        let mut values = serde_json::from_str::<Vec<String>>(&input)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        let old = c.get::<String>(1)?;
        let new = c.get::<String>(2)?;
        for value in &mut values {
            if *value == old {
                value.clone_from(&new)
            }
        }
        Ok(Some(serde_json::json!(values).to_string()))
    })?;
    c.create_scalar_function("json_contains", 2, fixed, |c| {
        let Some((a, b)) = c.get::<Option<String>>(0)?.zip(c.get::<Option<String>>(1)?) else {
            return Ok(None);
        };
        let parse = |s: &str| {
            serde_json::from_str::<serde_json::Value>(s)
                .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))
        };
        Ok(Some(contains(&parse(&a)?, &parse(&b)?)))
    })?;
    c.create_scalar_function("registry_json_path", 2, fixed, |c| {
        let Some(input) = c.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        let path = c.get::<String>(1)?;
        if path == "{}" {
            return Ok(Some(input));
        }
        let value: serde_json::Value = serde_json::from_str(&input)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(path
            .trim_matches(['{', '}'])
            .split(',')
            .try_fold(&value, |v, k| v.get(k))
            .filter(|v| !v.is_null())
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            }))
    })?;
    Ok(())
}
pub fn is_lease(sql: &str) -> bool {
    matches!(
        sql.split_once('(').map(|p| p.0.trim()),
        Some(
            "SELECT registry_lease"
                | "SELECT registry_release"
                | "SELECT registry_tx_lease"
                | "SELECT registry_try_lease"
                | "SELECT registry_try_tx_lease"
        )
    )
}
pub fn lock_key(query: &str, args: Vec<Cell>) -> Result<String> {
    let body = query
        .split_once('(')
        .ok_or_else(|| Error::invalid("lock"))?
        .1;
    Ok(format!("{body}:{args:?}"))
}
static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)'(?:''|[^'])*'|"(?:""|[^"])*"|--[^\n]*|/\*.*?\*/"#).unwrap()
});
static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
 (r"(?i)\bak_rpm_repodata_depth\(id\)","COALESCE((SELECT CAST(value AS INTEGER) FROM repository_config WHERE repository_id=repositories.id AND key='repodata_depth'),0)"),
 (r"(?i)\bak_rpm_repodata_depth\((\$\d+|[\w.]+)\)","COALESCE((SELECT CAST(value AS INTEGER) FROM repository_config WHERE repository_id=$1 AND key='repodata_depth'),0)"),
 (r"(?i)\bto_jsonb\(\s*(\$\d+|[\w.]+)::bool(?:ean)?\s*\)","json(CASE WHEN $1 IS NULL THEN 'null' WHEN $1 THEN 'true' ELSE 'false' END)"),
 (r"(?i)::\s*(?:double precision|character varying|timestamp with time zone|[a-z_][a-z0-9_]*)(?:\[\])?",""),
 (r"\$([0-9]+)","?${1}"),
 (r"(?i)\bFOR\s+(?:NO KEY UPDATE|UPDATE|KEY SHARE|SHARE)(?:\s+OF\s+[a-z0-9_,]+)?(?:\s+(?:SKIP LOCKED|NOWAIT))?\s*(?:;|$|\))"," )ENDLOCK"),
 (r"(?i)\b(?:now|clock_timestamp|transaction_timestamp)\(\)\s*([-+])\s*(?:interval\s+)?(@\d+@)","strftime('%Y-%m-%dT%H:%M:%f000Z','now','$1'||$2)"),
 (r"(?i)\b(?:now|clock_timestamp|transaction_timestamp)\(\)","clock_time()"),
 (r"(?i)\bILIKE\b","LIKE"),
 (r"(?i)\b(?:btrim|jsonb_array_length|jsonb_typeof|char_length|jsonb_build_object|jsonb_build_array|jsonb_agg|array_agg|bool_or|bool_and|registry_event)\s*\(","FUNC("),
 (r"(?i)\bARRAY\s*\[([^\[\]]*)\]","json_array($1)"),
 (r"(?i)<>\s*ALL\s*\((\?\d+)\)"," NOT IN (SELECT value FROM json_each($1))"),
 (r"(?i)=\s*ANY\s*\((\?\d+|json_array\([^)]*\))\)"," IN (SELECT value FROM json_each($1))"),
 (r"(?i)\bEXTRACT\s*\(\s*EPOCH\s+FROM\s+([\w.]+|clock_time\(\))\s*\)","unixepoch($1)"),
 (r"(?i)\bIS NOT DISTINCT FROM\b","IS"),
 (r"(?i)\bIS DISTINCT FROM\b","IS NOT"),
 (r"(?i)\bpublic\.",""),
 (r"(?i)\bOFFSET (\?\d+) LIMIT (\?\d+)","LIMIT $2 OFFSET $1"),
 (r"(?i)\bLEFT\(([^,]+),","substr($1,1,"),
 (r"(?i)\bRIGHT\(([\w.]+),\s*(length\(\?\d+\)\s*\+\s*\d+)\)","substr($1,-($2))"),
 (r"(?i)\bsubstring\(\s*([\w.]+|\?\d+)\s+FROM\s+(\d+|length\(@\d+@\)\s*\+\s*\d+)\s*\)","substr($1,$2)"),
 (r"(?i)\bEXTRACT\s*\(\s*DAY\s+FROM\s+clock_time\(\)\s*-\s*([\w.]+)\s*\)","CAST((unixepoch('now')-unixepoch($1))/86400 AS INTEGER)"),
 (r"(?i)\bRIGHT\(([^,]+),\s*([0-9?]+)\)","substr($1,-$2)"),
 (r"(?i)\bLEAST\(","min("),
 (r"(?i)(coalesce\([\w.]+,\s*@\d+@\)|[\w.]+)\s+~\s+ANY\s*\((\?\d+)\)","EXISTS(SELECT 1 FROM json_each($2) AS registry_patterns WHERE $1 REGEXP registry_patterns.value)"),
 (r"\s+!~\s+"," NOT REGEXP "),
 (r"\s+~\s+"," REGEXP "),
 (r"(?i)\bOFFSET\s+(\?\d+)\s+LIMIT\s+(\?\d+)","LIMIT $2 OFFSET $1"),
 (r"(?i)\b(clock_time\(\)|current_date|[a-z_]\w*(?:\.\w+)?)\s*([-+])\s*make_interval\(\s*(secs|mins|hours|days|weeks)\s*=>\s*((?:[^()]|\((?:[^()]|\([^()]*\))*\))*)\)","registry_shift($1,$2($4),'$3')"),
 (r"(?i)\bEXTRACT\s*\(\s*EPOCH\s+FROM\s+\(\s*([\w.?]+|clock_time\(\))\s*-\s*([\w.?]+|clock_time\(\))\s*\)\s*\)","((julianday($1)-julianday($2))*86400.0)"),
 (r"(?i)\b([\w.]+)\s+\?\s*(@\d+@|\?\d+)","json_has($1,$2)"),
 (r"(?i)\b([\w.]+|lower\([\w.]+\))\s+LIKE\s+ANY\s*\((\?\d+|json_array\([^)]*\))\)","EXISTS(SELECT 1 FROM json_each($2) AS patterns WHERE $1 LIKE patterns.value)"),
 (r"(?i)=\s*ANY\s*\(([\w.]+)\)"," IN (SELECT value FROM json_each($1))"),
 (r"(?i)\bto_jsonb\s*\(","json_quote("),
 (r"(?i)\bjsonb_set\(([\w.]+),\s*(@\d+@),\s*(\?\d+|@\d+@)\s*\)","json_set($1,$2,json($3))"),
 (r"(?i)\bjsonb_set\s*\(","json_set("),
 (r"(?i)\barray_length\(([\w.?]+),\s*1\)","nullif(json_array_length($1),0)"),
 (r"(?i)\bcardinality\(","json_array_length("),
 (r"(?i)\b(select\s+(?:distinct\s+)?(?:\?\d+,\s*)?)unnest\((\?\d+)\)(\s*,\s*\?\d+)?\s+on conflict","${1}value$3 FROM json_each($2) WHERE true ON CONFLICT"),
 (r"(?i)\bFROM\s+unnest\((\?\d+)\)\s+(?:AS\s+)?([a-z_]\w*)\s+(ON CONFLICT|CROSS JOIN)","FROM (SELECT value AS $2 FROM json_each($1)) $3"),
 (r"(?i)\bFROM ([a-z_]\w*)\s+ON CONFLICT","FROM $1 WHERE TRUE ON CONFLICT"),
 (r"(?i)\bRIGHT\(([\w.]+),\s*(length\([^)]+\)|-\d+)\)","substr($1,-($2))"),

 (r"(?i)(\(\s*[\w.]+(?:\s*->\s*@\d+@)+\s*\)|\b[\w.]+(?:\s*->\s*@\d+@)+)\s+\?\s*(@\d+@|\?\d+)","json_has($1,$2)"),
 (r"(?i)SELECT\s+(?:1\s+)?FROM\s+information_schema.tables\s+WHERE\s+table_name\s*=","SELECT 1 FROM sqlite_schema WHERE type='table' AND name="),
 (r"(?i)=\s*ANY\s*\(\s*SELECT\b"," IN (SELECT"),
 (r"(?i)\bEXTRACT\s*\(\s*EPOCH\s+FROM\s+clock_time\(\)\s*-\s*(MIN\(\w+\)|[\w.]+)\s*\)","(unixepoch('now')-unixepoch($1))"),
 (r"(?i)\b(UPDATE|DELETE FROM)\s+([a-z_]\w*)\s+([a-z]\w*)\s+(SET|WHERE|USING)\b","$1 $2 AS $3 $4"),
 (r"(?is)\bclock_time\(\)\s*([-+])\s*\(\s*(\?\d+|CASE\s+WHEN\s+[^()]+?\s+END)\s*\|\|\s*(@\d+@)\s*\)","strftime('%Y-%m-%dT%H:%M:%f000Z','now','$1'||($2)||$3)"),
 (r"(?i)\bclock_time\(\)\s*-\s*\((\?\d+)\s*\*\s*interval\s+@\d+@\)","registry_shift(clock_time(),-($1),'secs')"),
 (r"(?i)clock_time\(\)\s*-\s*([\w.]+)\s*>=\s*make_interval\(days\s*=>\s*(\?\d+)\)","$1 <= registry_shift(clock_time(),-($2),'days')"),
 (r"(?i)!=\s*ALL\s*\((\?\d+)\)"," NOT IN (SELECT value FROM json_each($1))"),
 (r"(?i)\bposition\s*\((@\d+@|\?\d+)\s+in\s+([\w.]+|substr\([^)]+\))\)","instr($2,$1)"),
 (r"(?i)\btrim\(leading\s+(@\d+@)\s+from\s+([\w.]+)\)","ltrim($2,$1)"),
 (r"(?i)\b(?:cross join )?lateral\s+jsonb_array_elements\(","CROSS JOIN json_each("),
 (r"(?i)jsonb_each\(","json_each("),
 (r"(?i)jsonb_object_agg\(","json_group_object("),
 (r"(?i)jsonb_exists\(","json_has("),
 (r"(?i)\b(xmax\s*=\s*0)\b","registry_inserted()"),
 (r"(?i)(\b[\w.]+(?:\s*->\s*@\d+@)*|\([\w.]+\s*->\s*@\d+@\s*->\s*@\d+@\))\s*@>\s*(\?\d+|json_array\(json_object\((?:[^()]|\([^()]*\))*\)\)|[\w.]+)","json_contains($1,$2)"),
 (r"(?i)\b(UNNEST)\((\?\d+)\)\s+WITH ORDINALITY AS (\w+)\((\w+),\s*(\w+)\)","(SELECT value AS $4,key+1 AS $5 FROM json_each($2)) AS $3"),
 (r"(?i)jsonb_array_elements\(staged_parts\)->>(@\d+@)\s+FROM incus_upload_sessions WHERE id", "parts.value->>$1 FROM incus_upload_sessions i, json_each(i.staged_parts) AS parts WHERE i.id"),
 (r"(?i)(@\d+@|\?\d+)\s+~\s+","$1 REGEXP "),
 (r"(?i)\bSELECT\s+scan_result_id\s+FROM\s+artifact_current_scan_ids\(([\w.?]+)\)", "SELECT scan_result_id FROM registry_scan_ids WHERE artifact_id=$1"),
 (r"(?i)\bFROM information_schema.tables\b","FROM (SELECT name AS table_name, 'public' AS table_schema, 'BASE TABLE' AS table_type FROM sqlite_schema WHERE type='table')"),
 (r"(?i)\bAT TIME ZONE @\d+@",""),
 (r"(?i)\bFROM unnest\(([\w.]+)\) (?:AS )?(\w+)","FROM (SELECT value AS $2 FROM json_each($1))"),
 (r"(?i)\bjson_set\(([\w.]+),\s*(@\d+@),","json_set($1,'$.'||replace(trim($2,'{}'),',','.'),"),
 (r"(?i)\b([\w.]+)\s*#>>\s*(@\d+@)","registry_json_path($1,$2)"),
 (r"(?i)\bsubstr\(trim\(([\w.]+),1,\s*(@\d+@)\),\s*length\((\?\d+)\)\)","substr(trim($1,$2),1,length($3))"),
 (r"(?i)\bFROM nexus_ldap_config ON CONFLICT","FROM nexus_ldap_config WHERE true ON CONFLICT"),
 (r"(?i)\bjson_each\((\?\d+)\) WITH ORDINALITY","json_each($1)"),
 (r"(?i)\bjsonb_array_elements_text\(","json_each("),
 (r"(?i)\bcurrent_schema\(\)","'public'"),
 (r"(?i)\bFROM\s+UNNEST\((\?\d+)\)\s+AS\s+(\w+)\s*$","FROM (SELECT value AS $2 FROM json_each($1))"),
 (r"(?i)\bFROM \(SELECT value AS (\w+) FROM json_each\((\?\d+)\)\)\s+ON CONFLICT","FROM (SELECT value AS $1 FROM json_each($2)) WHERE TRUE ON CONFLICT"),
 (r"(?i)\btrim\(leading\s+(@\d+@)\s+from\s+([\w.]+)\)","ltrim($2,$1)"),
 (r"(?i)\bsubstring\(([\w.]+)\s+from\s+(@\d+@)\)","registry_match($1,$2)"),
 (r"(?i)\bRIGHT\(([\w.]+),\s*length\((\?\d+)\)\)","substr($1,-length($2))"),
 (r"(?i)\barray\s*\(\s*SELECT\s+(DISTINCT\s+)?([\w.]+)\s+FROM\b","(SELECT json_group_array($1$2) FROM"),
 (r"(?i)\bjson_group_array\(([\w.]+)\s+ORDER BY\s+([\w.]+)\s+DESC\)\)\[1\]","json_group_array($1 ORDER BY $2 DESC))->>0"),
 (r"(?i)\bFROM\s+unnest\((\?\d+),\s*(\?\d+)\)\s+ON CONFLICT","FROM (SELECT a.value,b.value FROM json_each($1) a JOIN json_each($2) b USING(key)) WHERE TRUE ON CONFLICT"),
].into_iter().map(|(r,s)|(Regex::new(r).unwrap(),s)).collect()
});
pub fn lower(sql: &str) -> String {
    let original = crate::archive::expand(sql);
    let sql = original.as_str();
    let mut literals = vec![];
    let mut q = TOKENS
        .replace_all(sql, |c: &regex::Captures<'_>| {
            let s = c[0].to_owned();
            if s.starts_with("--") || s.starts_with("/*") {
                return " ".to_owned();
            }
            let n = literals.len();
            literals.push(s);
            format!("@{n}@")
        })
        .into_owned();
    for (r, template) in RULES.iter() {
        if *template == "FUNC(" {
            q = r
                .replace_all(&q, |c: &regex::Captures<'_>| {
                    match c[0]
                        .trim_end_matches('(')
                        .trim()
                        .to_ascii_lowercase()
                        .as_str()
                    {
                        "btrim" => "trim(",
                        "jsonb_array_length" => "json_array_length(",
                        "jsonb_typeof" => "registry_json_type(",
                        "char_length" => "length(",
                        "jsonb_build_object" => "json_object(",
                        "jsonb_build_array" => "json_array(",
                        "array_agg" | "jsonb_agg" => "json_group_array(",
                        "bool_or" => "max(",
                        "bool_and" => "min(",
                        "registry_event" => "registry_event(",
                        _ => unreachable!(),
                    }
                })
                .into_owned();
        } else if template.ends_with("ENDLOCK") {
            q = r
                .replace_all(
                    &q,
                    |c: &regex::Captures<'_>| if c[0].ends_with(')') { ")" } else { " " },
                )
                .into_owned();
        } else if let std::borrow::Cow::Owned(s) = r.replace_all(&q, *template) {
            q = s;
        }
    }
    let q = mutation(distinct(unnest(q)));
    static SLOT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(\bESCAPE\s+)?@([0-9]+)@").unwrap());
    SLOT.replace_all(&q, |c: &regex::Captures<'_>| {
        let literal = &literals[c[2].parse::<usize>().unwrap()];
        match c.get(1) {
            // SQLite already treats backslashes literally in LIKE. An
            // explicit escape must be exactly one character there.
            Some(_) if literal == "''" => String::new(),
            Some(prefix) => format!("{}{literal}", prefix.as_str()),
            None => literal.clone(),
        }
    })
    .into_owned()
}

fn unnest(sql: String) -> String {
    static SERIES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\bunnest\(\s*((?:\?\d+\s*,\s*)*\?\d+)\s*\)\s+(?:AS\s+)?([a-z_]\w*)\s*\(\s*([\w,\s]+)\s*\)").unwrap()
    });
    let sql = SERIES.replace_all(&sql, |c: &regex::Captures<'_>| {
        let args = c[1].split(',').map(str::trim).collect::<Vec<_>>();
        let names = c[3].split(',').map(str::trim).collect::<Vec<_>>();
        if args.len() != names.len() {
            return c[0].to_owned();
        }
        let cols = args
            .iter()
            .zip(names)
            .map(|(arg, name)| {
                let field = format!("json_extract({arg},'$['||keys.key||']')");
                let field = if c[2].eq_ignore_ascii_case("t")
                    && c[3].replace(' ', "") == "n,h,s"
                    && name != "n"
                {
                    format!("unhex({field})")
                } else {
                    field
                };
                format!("{field} AS \"{name}\"")
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "(SELECT {cols} FROM json_each({}) AS keys) AS {}",
            args[0], &c[2]
        )
    });
    static BARE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\bFROM\s+unnest\(\s*((?:\?\d+\s*,\s*)+\?\d+)\s*\)").unwrap()
    });
    let sql = BARE.replace_all(&sql, |c: &regex::Captures<'_>| {
        let args = c[1].split(',').map(str::trim).collect::<Vec<_>>();
        let cols = args
            .iter()
            .map(|arg| format!("json_extract({arg},'$['||keys.key||']')"))
            .collect::<Vec<_>>()
            .join(",");
        format!("FROM (SELECT {cols} FROM json_each({}) AS keys)", args[0])
    });
    static CONFLICT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(FROM json_each\(\?\d+\) AS keys\)\s*(?:AS\s+[a-z_]\w*)?)\s+ON CONFLICT")
            .unwrap()
    });
    CONFLICT
        .replace_all(&sql, "$1 WHERE TRUE ON CONFLICT")
        .into_owned()
}

// SQL grouping and ordering must be taken from this SELECT, never from a
// correlated subquery or its caller. Quotes are already tokenized here.
fn boundary(text: &str, keywords: &[&str]) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'(' {
            depth += 1;
            continue;
        }
        if b == b')' {
            if depth == 0 {
                return i;
            }
            depth -= 1;
            continue;
        }
        if depth == 0
            && (b == b';'
                || ((i == 0 || bytes[i - 1].is_ascii_whitespace())
                    && b.is_ascii_alphabetic()
                    && keywords.iter().any(|k| {
                        bytes[i..]
                            .get(..k.len())
                            .is_some_and(|s| s.eq_ignore_ascii_case(k.as_bytes()))
                            && bytes
                                .get(i + k.len())
                                .is_none_or(|b| b.is_ascii_whitespace() || *b == b'(')
                    })))
        {
            return i;
        }
    }
    text.len()
}
fn distinct(mut q: String) -> String {
    static START: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\bSELECT\s+DISTINCT\s+ON\s*\(").unwrap());
    while let Some(m) = START.find_iter(&q).last() {
        let part = &q[m.end()..];
        let stop = boundary(part, &[]);
        let Some(rest) = part.get(stop + 1..) else {
            break;
        };
        let fields = &rest[..boundary(rest, &["FROM"])];
        let source = &rest[fields.len()..];
        let from = &source[..boundary(source, &["ORDER", "LIMIT", "OFFSET"])];
        let tail = &source[from.len()..];
        let order = &tail[..boundary(tail, &["LIMIT", "OFFSET"])];
        let order = order.replace("repo_priority", "array_position(?1, a.repository_id)");
        let replacement=format!("SELECT * FROM (SELECT {fields},row_number() OVER(PARTITION BY {} {order}) AS _registry_rank {from}) WHERE _registry_rank=1 ",&part[..stop]);
        let end = q.len() - tail.len() + tail[..boundary(tail, &["LIMIT", "OFFSET"])].len();
        q.replace_range(m.start()..end, &replacement)
    }
    q
}

fn contains(value: &serde_json::Value, subset: &serde_json::Value) -> bool {
    use serde_json::Value::*;
    match (value, subset) {
        (Object(a), Object(b)) => b
            .iter()
            .all(|(k, v)| a.get(k).is_some_and(|s| contains(s, v))),
        (Array(a), Array(b)) => b.iter().all(|v| a.iter().any(|s| contains(s, v))),
        _ => value == subset,
    }
}
fn mutation(mut q: String) -> String {
    static ALIAS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(DELETE FROM|UPDATE) (\w+) AS (\w+) (USING|SET|WHERE)\b").unwrap()
    });
    if let Some(cap) = ALIAS.captures(&q) {
        let alias = cap[3].to_owned();
        let start = cap.get(0).unwrap().end();
        if cap[4].eq_ignore_ascii_case("using") {
            let from = &q[start..];
            let pos = boundary(from, &["WHERE"]);
            let end = boundary(from, &["RETURNING"]);
            if pos < end {
                let nested = format!(" WHERE EXISTS (SELECT 1 FROM {}) ", &from[..end]);
                q.replace_range(start - 5..start + end, &nested);
            }
        }
        if let Some(pos) = q.to_ascii_uppercase().rfind("RETURNING ") {
            let cols = q[pos..].replace(&format!("{alias}."), "");
            q.replace_range(pos.., &cols)
        }
    }
    q
}

// A modifying CTE returns a relation. Evaluate the modification once inside
// the enclosing transaction and expose its RETURNING rows to the next step.
pub struct Step {
    pub first: String,
    pub name: String,
    pub rest: String,
}
pub fn modifying_cte(q: &str) -> Option<Step> {
    if !q.trim_start().to_ascii_uppercase().starts_with("WITH ") {
        return None;
    }
    static CTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:\bWITH|,)\s+([a-z_]\w*)\s+AS\s*\(\s*(DELETE|UPDATE|INSERT)\b").unwrap()
    });
    let blank = TOKENS.replace_all(q, |c: &regex::Captures<'_>| " ".repeat(c[0].len()));
    let parts = CTE.captures(&blank)?;
    let start = parts.get(2)?.start();
    let before = &q[..parts.get(0)?.start()];
    let prefix = if before.trim().is_empty() { "" } else { before };
    let end = start + boundary(&blank[start..], &[]);
    let tail = q.get(end + 1..)?.trim_start();
    let rest = if let Some(extra) = tail.strip_prefix(',') {
        if prefix.is_empty() {
            format!("WITH {extra}")
        } else {
            format!("{prefix},{extra}")
        }
    } else {
        format!("{prefix} {tail}")
    };
    Some(Step {
        first: format!("{prefix} {}", &q[start..end]),
        name: parts[1].to_owned(),
        rest,
    })
}
