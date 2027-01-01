//! The custom-webhook template language: the Go `text/template` subset the
//! platform's custom webhooks use (REQ-INTEGRATIONS-006, -034).
//!
//! - `{{ .a.b }}` prints a field of the root (the delivered envelope plus
//!   the handler's `secrets`); `{{ . }}` prints the root itself. A missing
//!   key prints `<no value>`, as Go's default `missingkey` does.
//! - `{{ json X }}` / `{{ X | json }}` print `X` as JSON text, `{{ yaml X }}`
//!   / `{{ X | yaml }}` as YAML text. They are the only functions.
//! - `{{- ` and ` -}}` trim the whitespace before/after the action,
//!   `{{/* ... */}}` is a comment.
//!
//! Escaping follows what the original delivers: an action placed inside a
//! JSON string literal of a payload ([`Context::Json`]) has its output escaped
//! for that string (quotes, backslashes, line breaks), so `"{{ json .data }}"`
//! stays one valid JSON string holding the JSON text. Outside a string, and
//! in header values ([`Context::Plain`]), output is inserted verbatim.

use serde_json::Value;

/// Where the rendered text goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// A payload: actions inside a JSON string literal are escaped for it.
    Json,
    /// A header value: nothing is escaped.
    Plain,
}

/// Go's placeholder for a missing map key.
pub const NO_VALUE: &str = "<no value>";

/// Render `template` against `root`. Fails on an action outside the
/// supported subset (unknown function, unclosed `{{`).
pub fn render(template: &str, root: &Value, ctx: Context) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut in_string = false;
    let mut rest = template;
    let mut trim_next = false;
    while !rest.is_empty() {
        let (literal, action) = match rest.find("{{") {
            Some(i) => (&rest[..i], Some(&rest[i + 2..])),
            None => (rest, None),
        };
        let mut literal = if trim_next {
            literal.trim_start()
        } else {
            literal
        };
        let Some(after_open) = action else {
            out.push_str(literal);
            break;
        };
        let close = after_open
            .find("}}")
            .ok_or_else(|| "unclosed action in template".to_string())?;
        let mut inner = &after_open[..close];
        if let Some(stripped) = trim_marker_left(inner) {
            literal = literal.trim_end();
            inner = stripped;
        }
        trim_next = false;
        if let Some(stripped) = trim_marker_right(inner) {
            trim_next = true;
            inner = stripped;
        }
        in_string = scan_literal(literal, in_string);
        out.push_str(literal);
        let text = action_text(inner.trim(), root)?;
        if ctx == Context::Json && in_string {
            out.push_str(&escape_for_json_string(&text));
        } else {
            out.push_str(&text);
        }
        rest = &after_open[close + 2..];
    }
    Ok(out)
}

/// `{{- x` (the dash must be followed by whitespace, as in Go).
fn trim_marker_left(inner: &str) -> Option<&str> {
    let s = inner.strip_prefix('-')?;
    s.starts_with(char::is_whitespace).then_some(s)
}

/// `x -}}`.
fn trim_marker_right(inner: &str) -> Option<&str> {
    let s = inner.strip_suffix('-')?;
    s.ends_with(char::is_whitespace).then_some(s)
}

/// Track whether the literal text leaves us inside a JSON string.
fn scan_literal(text: &str, mut in_string: bool) -> bool {
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if in_string => {
                chars.next();
            }
            '"' => in_string = !in_string,
            _ => {}
        }
    }
    in_string
}

fn escape_for_json_string(text: &str) -> String {
    let quoted = serde_json::to_string(text).unwrap_or_default();
    quoted[1..quoted.len() - 1].to_string()
}

/// The text one action prints.
fn action_text(inner: &str, root: &Value) -> Result<String, String> {
    if inner.starts_with("/*") && inner.ends_with("*/") {
        return Ok(String::new());
    }
    let tokens: Vec<&str> = inner.split_whitespace().collect();
    let (function, path) = match tokens.as_slice() {
        [path] => (None, *path),
        [f, path] => (Some(*f), *path),
        [path, "|", f] => (Some(*f), *path),
        _ => return Err(format!("unsupported template action \"{inner}\"")),
    };
    let value = lookup(root, path)?;
    match function {
        None => Ok(value.map_or_else(|| NO_VALUE.to_string(), go_print)),
        Some("json") => {
            serde_json::to_string(value.unwrap_or(&Value::Null)).map_err(|e| e.to_string())
        }
        Some("yaml") => {
            serde_yaml::to_string(value.unwrap_or(&Value::Null)).map_err(|e| e.to_string())
        }
        Some(other) => Err(format!("function \"{other}\" not defined")),
    }
}

/// Resolve `.a.b` (or `$.a.b`, `.`, `$`) against `root`; `None` when a key
/// is missing.
fn lookup<'a>(root: &'a Value, path: &str) -> Result<Option<&'a Value>, String> {
    let path = path.strip_prefix('$').unwrap_or(path);
    if path.is_empty() || path == "." {
        return Ok(Some(root));
    }
    let Some(fields) = path.strip_prefix('.') else {
        return Err(format!("unsupported template operand \"{path}\""));
    };
    let mut current = root;
    for field in fields.split('.') {
        if field.is_empty() {
            return Err(format!("unsupported template operand \"{path}\""));
        }
        match current.get(field) {
            Some(v) => current = v,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// Go's `%v` of a decoded JSON value: strings bare, `<nil>`, `[a b]`,
/// `map[k:v]` (keys sorted).
pub fn go_print(value: &Value) -> String {
    match value {
        Value::Null => "<nil>".into(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(go_print).collect();
            format!("[{}]", items.join(" "))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let items: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{k}:{}", go_print(&map[k])))
                .collect();
            format!("map[{}]", items.join(" "))
        }
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn root() -> Value {
        json!({
            "domain": "artifact",
            "event_type": "deployed",
            "subscription_key": "sk",
            "jpd_origin": "http://127.0.0.1:8680",
            "source": "jfrog/jfrt@artifact-keeper",
            "data": {
                "repo_key": "src",
                "path": "dir/a.txt",
                "name": "a.txt",
                "sha256": "ab",
                "size": 22,
                "user_context": {"id": "admin", "is_token": false, "realm": "internal"}
            },
            "secrets": {"tok": "s3cr\"et"}
        })
    }

    fn json_payload(t: &str) -> Value {
        let text = render(t, &root(), Context::Json).unwrap();
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn fields_render_bare_and_missing_keys_as_no_value() {
        let v = json_payload(
            r#"{"et":"{{ .event_type }}","p":"{{.data.path}}","size":"{{ .data.size }}","uid":"{{ .data.user_context.id }}","uc":"{{ .userContext }}","miss":"{{ .data.no_such_key }}"}"#,
        );
        assert_eq!(v["et"], "deployed");
        assert_eq!(v["p"], "dir/a.txt");
        assert_eq!(v["size"], "22");
        assert_eq!(v["uid"], "admin");
        assert_eq!(v["uc"], NO_VALUE);
        assert_eq!(v["miss"], NO_VALUE);
    }

    #[test]
    fn json_inside_a_string_is_escaped_json_text() {
        let v = json_payload(r#"{"raw":"{{ json .data }}","j":"{{ json .data.name }}"}"#);
        let raw: Value = serde_json::from_str(v["raw"].as_str().unwrap()).unwrap();
        assert_eq!(raw, root()["data"]);
        assert!(raw["size"].is_number());
        assert_eq!(v["j"], "\"a.txt\"");
    }

    #[test]
    fn json_outside_a_string_is_inserted_verbatim() {
        let v = json_payload(r#"{"data": {{ .data | json }}, "n": {{ .data.size }}}"#);
        assert_eq!(v["data"], root()["data"]);
        assert_eq!(v["n"], 22);
    }

    #[test]
    fn yaml_renders_one_key_per_line_and_nested_blocks() {
        let v = json_payload(r#"{"y":"{{ yaml .data }}"}"#);
        let y = v["y"].as_str().unwrap();
        assert!(y.lines().any(|l| l == "repo_key: src"), "{y}");
        assert!(y.lines().any(|l| l == "path: dir/a.txt"), "{y}");
        assert!(y.lines().any(|l| l == "user_context:"), "{y}");
        assert!(y.lines().any(|l| l == "  id: admin"), "{y}");
    }

    #[test]
    fn header_values_are_not_escaped() {
        let h = render("Bearer {{.secrets.tok}}", &root(), Context::Plain).unwrap();
        assert_eq!(h, "Bearer s3cr\"et");
        // In a payload string the same secret is escaped.
        let v = json_payload(r#"{"t":"{{.secrets.tok}}"}"#);
        assert_eq!(v["t"], "s3cr\"et");
    }

    #[test]
    fn escaped_quotes_in_literals_keep_the_string_state() {
        let t = r#"{"a":"x\"{{ .data.name }}\"","b":{{ .data.size }}}"#;
        let v = json_payload(t);
        assert_eq!(v["a"], "x\"a.txt\"");
        assert_eq!(v["b"], 22);
    }

    #[test]
    fn trim_markers_and_comments() {
        let out = render("a  {{- .domain -}}  b{{/* c */}}", &root(), Context::Plain).unwrap();
        assert_eq!(out, "aartifactb");
        // `{{-3}}` is not a trim marker (no whitespace after the dash).
        assert!(render("{{-3}}", &root(), Context::Plain).is_err());
    }

    #[test]
    fn go_print_of_composites() {
        assert_eq!(go_print(&json!(null)), "<nil>");
        assert_eq!(go_print(&json!([1, "a", true])), "[1 a true]");
        assert_eq!(
            go_print(&json!({"b": 1, "a": {"c": "d"}})),
            "map[a:map[c:d] b:1]"
        );
        let whole = render("{{ . }}", &json!({"k": "v"}), Context::Plain).unwrap();
        assert_eq!(whole, "map[k:v]");
        assert_eq!(
            render("{{ $.k }}", &json!({"k": "v"}), Context::Plain).unwrap(),
            "v"
        );
    }

    #[test]
    fn unsupported_actions_fail() {
        assert!(render("{{ .a", &root(), Context::Plain).is_err());
        assert!(render("{{ printf .a }}", &root(), Context::Plain).is_err());
        assert!(render("{{ a b c d }}", &root(), Context::Plain).is_err());
        assert!(render("{{ data }}", &root(), Context::Plain).is_err());
        assert!(render("{{ .data..name }}", &root(), Context::Plain).is_err());
        assert_eq!(
            render("{{ json .nope }}", &root(), Context::Plain).unwrap(),
            "null"
        );
        assert_eq!(
            render("no actions", &root(), Context::Plain).unwrap(),
            "no actions"
        );
    }
}
