//! Pure parts of the worker service: the action catalogue, worker
//! definitions and their validation, answer shapes. No I/O.

use std::sync::OnceLock;

use serde_json::{json, Map, Value};

use crate::compat::workers::{access_events, events};

/// Worker-service actions that are not platform events.
pub const GENERIC_EVENT: &str = "GENERIC_EVENT";
pub const SCHEDULED_EVENT: &str = "SCHEDULED_EVENT";

const WIKI: &str =
    "https://github.com/IndentiaPlatform/arsenal/blob/main/docs/registry-operations.md";

const GENERIC_SAMPLE: &str = "export default async (context: PlatformContext, data: any): Promise<any> => {\n  // Called over HTTP: POST /worker/api/v1/execute/<workerKey> with a JSON body.\n  console.log(`GENERIC_EVENT payload: ${JSON.stringify(data)}`);\n  return { message: \"OK\" };\n};\n";
const SCHEDULED_SAMPLE: &str = "export default async (context: PlatformContext, data: ScheduledEventRequest): Promise<ScheduledEventResponse> => {\n  // Runs on the worker's cron schedule.\n  console.log(`triggered at ${data.triggerID}`);\n  return { message: \"OK\" };\n};\n";

fn own_action(name: &str, description: &str, sample: &str, payload: &str, req: &str) -> Value {
    json!({
        "action": {"application": "worker", "name": name},
        "description": description,
        "sampleCode": sample,
        "samplePayload": payload,
        "typesDefinitions": format!("interface {req} {{\n  [key: string]: any;\n}}\n"),
        "filterType": if name == SCHEDULED_EVENT { "schedule" } else { "none" },
        "mandatoryFilter": name == SCHEDULED_EVENT,
        "async": name == SCHEDULED_EVENT,
        "supportProjects": true,
        "wikiUrl": WIKI,
        "requestSchema": "{}",
        "executionRequestType": req,
    })
}

/// The v2 action catalogue: the Artifactory events, the Access events and
/// the worker service's own HTTP-triggered and scheduled actions.
pub fn actions() -> &'static [Value] {
    static ACTIONS: OnceLock<Vec<Value>> = OnceLock::new();
    ACTIONS.get_or_init(|| {
        let mut out = Vec::new();
        let af: Vec<Value> = serde_json::from_str(events::CATALOGUE).unwrap_or_default();
        for e in af {
            out.push(json!({
                "action": {"application": "artifactory", "name": e["name"]},
                "description": e["meta"]["description"],
                "sampleCode": e["sample"]["code"],
                "samplePayload": e["sample"]["payload"],
                "typesDefinitions": e["payloadDocumentation"],
                "filterType": e["filterType"],
                "mandatoryFilter": e["mandatoryFilter"],
                "async": e["isAsync"],
                "supportProjects": e["supportProjects"],
                "wikiUrl": e["meta"]["docUrl"].as_str().unwrap_or(WIKI),
                "requestSchema": "{}",
                "executionRequestType": e["executionRequestType"],
            }));
        }
        let access: Vec<Value> = serde_json::from_str(access_events::CATALOGUE).unwrap_or_default();
        for e in access {
            let name = e["action"]["name"].as_str().unwrap_or_default().to_string();
            let req = format!("{}Request", pascal(&name));
            out.push(json!({
                "action": e["action"],
                "description": e["description"],
                "sampleCode": e["sampleCode"],
                "samplePayload": e["samplePayload"],
                "typesDefinitions": format!("interface {req} {{\n  [key: string]: any;\n}}\n"),
                "filterType": e["filterType"],
                "mandatoryFilter": e["mandatoryFilter"],
                "async": e["isAsync"],
                "supportProjects": false,
                "wikiUrl": WIKI,
                "requestSchema": "{}",
                "executionRequestType": req,
            }));
        }
        out.push(own_action(
            GENERIC_EVENT,
            "Runs when called over HTTP (execute) with the request body as its data.",
            GENERIC_SAMPLE,
            "{\n  \"message\": \"hello\"\n}",
            "GenericEventRequest",
        ));
        out.push(own_action(
            SCHEDULED_EVENT,
            "Runs on a cron schedule (minute resolution) in the worker's timezone.",
            SCHEDULED_SAMPLE,
            "{\n  \"triggerID\": \"2026-12-08T10:00:00Z\"\n}",
            "ScheduledEventRequest",
        ));
        out
    })
}

fn pascal(name: &str) -> String {
    name.split('_')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + &c.as_str().to_ascii_lowercase(),
                None => String::new(),
            }
        })
        .collect()
}

/// The catalogue entry of action `name` (any application).
pub fn action(name: &str) -> Option<&'static Value> {
    actions().iter().find(|a| a["action"]["name"] == name)
}

/// The catalogue entry of `application`/`name`.
pub fn action_of(application: &str, name: &str) -> Option<&'static Value> {
    actions()
        .iter()
        .find(|a| a["action"]["name"] == name && a["action"]["application"] == application)
}

/// The v1 catalogue: action names.
pub fn action_names() -> Vec<Value> {
    actions()
        .iter()
        .map(|a| a["action"]["name"].clone())
        .collect()
}

/// TypeScript compiler options the service compiles workers with.
pub fn options() -> Value {
    json!({
        "compilerOptions": {
            "target": "ES2022",
            "module": "ES2022",
            "lib": ["ES2022"],
            "strict": false
        },
        "runtime": "deno",
        "timersAvailable": false
    })
}

/// Whether worker code imports a module (refused: workers are
/// self-contained; the runtime provides everything through `context`).
pub fn imports_a_module(code: &str) -> bool {
    code.lines().any(|line| {
        let t = line.trim_start();
        let static_import = t
            .strip_prefix("import")
            .is_some_and(|rest| rest.starts_with([' ', '{', '*', '"', '\'', '\t']));
        static_import || t.contains("import(") || t.contains("require(")
    })
}

/// A validated worker definition, ready to store.
#[derive(Debug, Clone, PartialEq)]
pub struct Definition {
    pub key: String,
    pub action: String,
    pub enabled: bool,
    pub project_key: Option<String>,
    /// Stored (returned) fields, without secrets.
    pub stored: Value,
    /// `secrets` of the request: `None` when absent (keep the stored ones).
    pub secrets: Option<Map<String, Value>>,
    /// Repository keys named by the artifact filter.
    pub repo_keys: Vec<String>,
}

/// Validation failure: `(status, message)`.
pub type Invalid = (u16, String);

fn bad(msg: impl Into<String>) -> Invalid {
    (400, msg.into())
}

/// Validate a create/update body. `project_query` is the `?projectKey=`.
pub fn validate(body: &Value, project_query: Option<&str>) -> Result<Definition, Invalid> {
    let obj = body
        .as_object()
        .ok_or_else(|| bad("The request body must be a JSON object"))?;
    let key = obj
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| bad("Missing mandatory field: key"))?;
    if !key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(bad(format!("Invalid worker key '{key}'")));
    }
    let action_name = obj
        .get("action")
        .and_then(|a| a.as_str().or_else(|| a["name"].as_str()))
        .ok_or_else(|| bad("Missing mandatory field: action"))?;
    let entry =
        action(action_name).ok_or_else(|| bad(format!("Unknown action '{action_name}'")))?;
    let code = obj
        .get("sourceCode")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| bad("Missing mandatory field: sourceCode"))?;
    if imports_a_module(&super::runtime::decode_source(code)) {
        return Err(bad(
            "Imports are not supported in worker code: use the APIs of the worker context",
        ));
    }
    let filter = obj.get("filterCriteria").cloned().unwrap_or(Value::Null);
    let mut repo_keys = Vec::new();
    if let Some(af) = filter
        .get("artifactFilterCriteria")
        .filter(|v| !v.is_null())
    {
        repo_keys = af["repoKeys"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|k| k.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let any = ["anyLocal", "anyRemote", "anyFederated"]
            .iter()
            .any(|f| af[*f].as_bool() == Some(true));
        if repo_keys.is_empty() && !any {
            return Err(bad(
                "artifactFilterCriteria must name at least one repository (repoKeys) or set anyLocal, anyRemote or anyFederated",
            ));
        }
    } else if entry["filterType"] == "repo" && entry["mandatoryFilter"] == true {
        return Err(bad(format!(
            "The action {action_name} requires a repository filter (filterCriteria.artifactFilterCriteria)"
        )));
    }
    if action_name == SCHEDULED_EVENT {
        let cron = filter["schedule"]["cron"].as_str().unwrap_or_default();
        if parse_cron(cron).is_none() {
            return Err(bad(format!(
                "A scheduled worker needs a valid 5-field cron expression (filterCriteria.schedule.cron), got '{cron}'"
            )));
        }
    }
    let project_key = project_query
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            obj.get("projectKey")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
        });
    let secrets = match obj.get("secrets") {
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|s| {
                    let k = s["key"].as_str()?;
                    Some((
                        k.to_string(),
                        s.get("value").cloned().unwrap_or(Value::Null),
                    ))
                })
                .collect(),
        ),
        Some(Value::Object(m)) => Some(m.clone()),
        _ => None,
    };
    let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let mut stored = json!({
        "key": key,
        "description": obj.get("description").and_then(Value::as_str).unwrap_or_default(),
        "enabled": enabled,
        "sourceCode": code,
        "action": action_name,
        "application": entry["action"]["application"],
        "filterCriteria": filter,
        "shared": obj.get("shared").and_then(Value::as_bool).unwrap_or(false),
        "debug": obj.get("debug").and_then(Value::as_bool).unwrap_or(false),
        "properties": obj.get("properties").filter(|p| p.is_array()).cloned().unwrap_or_else(|| json!([])),
    });
    if let Some(p) = &project_key {
        stored["projectKey"] = json!(p);
    }
    if stored["filterCriteria"].is_null() {
        stored.as_object_mut().map(|m| m.remove("filterCriteria"));
    }
    Ok(Definition {
        key: key.to_string(),
        action: action_name.to_string(),
        enabled,
        project_key,
        stored,
        secrets,
        repo_keys,
    })
}

/// Secrets after an update: entries with a string value replace, entries
/// without one keep the stored value of that key; keys not named are dropped.
pub fn merge_secrets(
    stored: &Map<String, Value>,
    given: &Map<String, Value>,
) -> Map<String, Value> {
    given
        .iter()
        .filter_map(|(k, v)| match v {
            Value::String(_) => Some((k.clone(), v.clone())),
            _ => stored.get(k).map(|old| (k.clone(), old.clone())),
        })
        .collect()
}

/// The answer of GET: the stored definition, secret keys, version.
pub fn answer(stored: &Value, secret_keys: &[String], version: i64) -> Value {
    let mut v = stored.clone();
    v["secrets"] = Value::Array(
        secret_keys
            .iter()
            .map(|k| json!({"key": k, "markedForRemoval": false}))
            .collect(),
    );
    v["version"] = json!({"number": version.to_string(), "description": ""});
    v
}

/// `properties` `[{key,value}]` as a map.
pub fn properties_map(stored: &Value) -> Map<String, Value> {
    stored["properties"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| Some((p["key"].as_str()?.to_string(), p["value"].clone())))
                .collect()
        })
        .unwrap_or_default()
}

/// A 5-field (minute-resolution) cron expression as a `cron` schedule.
pub fn parse_cron(expr: &str) -> Option<cron::Schedule> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return None;
    }
    format!("0 {}", fields.join(" ")).parse().ok()
}

/// `{"errors":[{"status","message"}]}`.
pub fn errors(status: u16, message: &str) -> Value {
    json!({"errors": [{"status": status, "message": message}]})
}

/// Whether the artifact filter of `stored` covers `repo` of `repo_type`.
pub fn filter_matches(stored: &Value, repo: &str, repo_type: &str, path: &str) -> bool {
    let af = &stored["filterCriteria"]["artifactFilterCriteria"];
    if af.is_null() {
        return true;
    }
    let named = af["repoKeys"]
        .as_array()
        .is_some_and(|a| a.iter().any(|k| k == repo));
    let any = match repo_type {
        "local" | "staging" => af["anyLocal"] == true,
        "remote" => af["anyRemote"] == true,
        "federated" => af["anyFederated"] == true,
        _ => false,
    };
    if !(named || any) {
        return false;
    }
    let globs = |f: &str| -> Vec<String> {
        af[f]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| p.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let inc = globs("includePatterns");
    let exc = globs("excludePatterns");
    let hit = |p: &String| glob_match(p, path);
    (inc.is_empty() || inc.iter().any(hit)) && !exc.iter().any(hit)
}

/// Ant-style glob: `**` any path, `*` within a segment, `?` one character.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let mut re = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    chars.next();
                    re.push_str("(?:.*/)?");
                } else {
                    re.push_str(".*");
                }
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
    }
    re.push('$');
    regex::Regex::new(&re).is_ok_and(|r| r.is_match(path.trim_start_matches('/')))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn body(extra: Value) -> Value {
        let mut b = json!({"key":"w1","action":"GENERIC_EVENT","sourceCode":"export default async () => ({});","enabled":true});
        for (k, v) in extra.as_object().unwrap() {
            b[k] = v.clone();
        }
        b
    }

    #[test]
    fn catalogue_has_unique_actions_with_every_field() {
        let all = actions();
        let mut seen = std::collections::HashSet::new();
        for a in all {
            let id = (
                a["action"]["application"].to_string(),
                a["action"]["name"].to_string(),
            );
            assert!(seen.insert(id), "duplicate {a}");
            for f in [
                "description",
                "sampleCode",
                "samplePayload",
                "typesDefinitions",
                "filterType",
                "wikiUrl",
                "requestSchema",
                "executionRequestType",
            ] {
                assert!(a[f].is_string(), "{f} of {}", a["action"]);
            }
            for f in ["mandatoryFilter", "async", "supportProjects"] {
                assert!(a[f].is_boolean(), "{f} of {}", a["action"]);
            }
            let p: Value = serde_json::from_str(a["samplePayload"].as_str().unwrap()).unwrap();
            assert!(p.is_object());
        }
        let bd = action_of("artifactory", "BEFORE_DOWNLOAD").unwrap();
        assert_eq!(bd["filterType"], "repo");
        assert_eq!(bd["mandatoryFilter"], true);
        assert!(action_of("access", "BEFORE_CREATE_TOKEN").is_some());
        assert!(action(GENERIC_EVENT).unwrap()["sampleCode"]
            .as_str()
            .unwrap()
            .contains("export default async"));
        assert!(action(SCHEDULED_EVENT).is_some());
        assert_eq!(action_names().len(), all.len());
    }

    #[test]
    fn imports_are_detected() {
        assert!(imports_a_module(
            "import fs from \"fs\"; export default async () => ({});"
        ));
        assert!(imports_a_module("const x = await import('x');"));
        assert!(imports_a_module("const x = require('x');"));
        assert!(!imports_a_module(
            "export default async () => ({ important: 1 });"
        ));
    }

    #[test]
    fn validation_refuses_bad_definitions() {
        assert_eq!(validate(&json!({}), None).unwrap_err().0, 400);
        assert!(validate(&body(json!({"action":"NOPE"})), None).is_err());
        assert!(validate(&body(json!({"sourceCode":"import x from 'y';"})), None).is_err());
        // mandatory repository filter
        assert!(validate(&body(json!({"action":"BEFORE_DOWNLOAD"})), None).is_err());
        // empty filter
        assert!(validate(&body(json!({"action":"BEFORE_DOWNLOAD","filterCriteria":{"artifactFilterCriteria":{"repoKeys":[]}}})), None).is_err());
        let ok = validate(&body(json!({"action":"BEFORE_DOWNLOAD","filterCriteria":{"artifactFilterCriteria":{"anyLocal":true}}})), None).unwrap();
        assert!(ok.repo_keys.is_empty());
        let d = validate(&body(json!({"action":"BEFORE_DOWNLOAD","filterCriteria":{"artifactFilterCriteria":{"repoKeys":["r1"]}}})), Some("p1")).unwrap();
        assert_eq!(d.repo_keys, vec!["r1"]);
        assert_eq!(d.project_key.as_deref(), Some("p1"));
        assert_eq!(d.stored["projectKey"], "p1");
        // scheduled needs a 5-field cron
        assert!(validate(&body(json!({"action":"SCHEDULED_EVENT"})), None).is_err());
        assert!(validate(&body(json!({"action":"SCHEDULED_EVENT","filterCriteria":{"schedule":{"cron":"0 0 4 * * *"}}})), None).is_err());
        assert!(validate(&body(json!({"action":"SCHEDULED_EVENT","filterCriteria":{"schedule":{"cron":"* * * * *","timezone":"UTC"}}})), None).is_ok());
    }

    #[test]
    fn secrets_are_split_off_and_merged() {
        let d = validate(&body(json!({"secrets":[{"key":"a","value":"1"}]})), None).unwrap();
        assert_eq!(d.secrets.unwrap()["a"], "1");
        assert!(d.stored.get("secrets").is_none());
        assert!(validate(&body(json!({})), None).unwrap().secrets.is_none());
        let stored: Map<String, Value> = serde_json::from_value(json!({"a":"1","b":"2"})).unwrap();
        let given: Map<String, Value> = serde_json::from_value(json!({"a":null,"c":"3"})).unwrap();
        assert_eq!(
            Value::Object(merge_secrets(&stored, &given)),
            json!({"a":"1","c":"3"})
        );
    }

    #[test]
    fn answer_lists_secret_keys_only() {
        let a = answer(&json!({"key":"k"}), &["tok".into()], 3);
        assert_eq!(
            a["secrets"],
            json!([{"key":"tok","markedForRemoval":false}])
        );
        assert_eq!(a["version"]["number"], "3");
    }

    #[test]
    fn filters_and_globs_match() {
        let s = json!({"filterCriteria":{"artifactFilterCriteria":{"repoKeys":["r"],"anyRemote":true,"includePatterns":["ep/**"],"excludePatterns":["ep/skip/**"]}}});
        assert!(filter_matches(&s, "r", "local", "ep/a/b.txt"));
        assert!(!filter_matches(&s, "r", "local", "ep/skip/b.txt"));
        assert!(!filter_matches(&s, "r", "local", "other/b.txt"));
        assert!(filter_matches(&s, "x", "remote", "ep/a"));
        assert!(!filter_matches(&s, "x", "local", "ep/a"));
        assert!(glob_match("**/*.jar", "a/b/c.jar"));
        assert!(glob_match("*.txt", "f.txt"));
        assert!(!glob_match("*.txt", "d/f.txt"));
    }

    #[test]
    fn cron_is_minute_resolution() {
        assert!(parse_cron("* * * * *").is_some());
        assert!(parse_cron("5 3 * * *").is_some());
        assert!(parse_cron("0 0 4 * * *").is_none());
        assert!(parse_cron("").is_none());
    }

    #[test]
    fn options_name_es2022() {
        assert!(options()
            .to_string()
            .to_ascii_lowercase()
            .contains("es2022"));
    }
}
