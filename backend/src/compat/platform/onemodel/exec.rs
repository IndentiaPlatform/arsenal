//! Validation and execution of a OneModel GraphQL request (plan task 8.2;
//! REQ-PLATFORM-005, REQ-FEDERATION-018, 019).
//!
//! - `__typename` on the root answers `Query`; `__schema` and
//!   `__type(name:)` project the static introspection documents of
//!   [`super::schema`] onto the selection.
//! - `grid { ... }` is validated against the schema (unknown fields and
//!   arguments, missing required arguments, enum values, input-object
//!   fields) and then answers `data: null` with one `404: Not Found` error
//!   per selected grid field: this deployment has no Platform Federation.
//!
//! A request that fails to parse answers `400`; a validation error answers
//! `200` with `errors` and no `data`, as GraphQL servers do.

use axum::http::StatusCode;
use serde_json::{json, Map, Value};

use super::parse::{parse, Field, GqlValue};
use super::schema::{lookup, schema_doc, type_doc, Kind, TypeRef, QUERY};

/// The answer of `POST /onemodel/api/v1/graphql` for `body`.
pub fn execute(body: &Value) -> (StatusCode, Value) {
    let Some(query) = body.get("query").and_then(Value::as_str) else {
        return bad_request("Must provide query string.");
    };
    let op = match parse(query) {
        Ok(op) => op,
        Err(msg) => return bad_request(&msg),
    };
    let vars = body.get("variables").and_then(Value::as_object);
    let selection: Vec<Field> = op
        .selection
        .iter()
        .map(|f| bind_field(f, vars, &op.defaults))
        .collect();

    let mut errors = Vec::new();
    for field in &selection {
        validate(field, QUERY, &mut errors);
    }
    if !errors.is_empty() {
        return (StatusCode::OK, json!({ "errors": errors_json(errors) }));
    }

    let mut data = Map::new();
    let mut resolver_errors = Vec::new();
    for field in &selection {
        let value = match field.name.as_str() {
            "__typename" => json!(QUERY),
            "__schema" => project(&schema_doc(), &field.selection),
            "__type" => {
                let name = arg(field, "name").and_then(string_of).unwrap_or_default();
                type_doc(&name).map_or(Value::Null, |d| project(&d, &field.selection))
            }
            "grid" => grid(field, &mut resolver_errors),
            _ => Value::Null,
        };
        data.insert(field.key().to_string(), value);
    }
    if resolver_errors.is_empty() {
        (StatusCode::OK, json!({ "data": data }))
    } else {
        // Every grid field is non-null: the error propagates to the root.
        (
            StatusCode::OK,
            json!({ "errors": resolver_errors, "data": null }),
        )
    }
}

fn bad_request(msg: &str) -> (StatusCode, Value) {
    (
        StatusCode::BAD_REQUEST,
        json!({ "errors": [{ "message": msg }] }),
    )
}

fn errors_json(messages: Vec<String>) -> Vec<Value> {
    messages
        .into_iter()
        .map(|m| json!({ "message": m, "extensions": { "code": "GRAPHQL_VALIDATION_FAILED" } }))
        .collect()
}

/// The grid namespace: `__typename` resolves, every other field is the
/// Platform Federation's and answers `404: Not Found`.
fn grid(field: &Field, errors: &mut Vec<Value>) -> Value {
    let mut out = Map::new();
    for sub in &field.selection {
        if sub.name == "__typename" {
            out.insert(sub.key().to_string(), json!("GridQueries"));
        } else {
            errors.push(json!({
                "message": "404: Not Found",
                "path": [field.key(), sub.key()],
                "extensions": { "code": "INTERNAL_SERVER_ERROR" },
            }));
        }
    }
    Value::Object(out)
}

// ---------------------------------------------------------------- variables

fn bind_field(
    f: &Field,
    vars: Option<&Map<String, Value>>,
    defaults: &[(String, GqlValue)],
) -> Field {
    Field {
        alias: f.alias.clone(),
        name: f.name.clone(),
        args: f
            .args
            .iter()
            .map(|(k, v)| (k.clone(), bind_value(v, vars, defaults)))
            .collect(),
        selection: f
            .selection
            .iter()
            .map(|s| bind_field(s, vars, defaults))
            .collect(),
    }
}

fn bind_value(
    v: &GqlValue,
    vars: Option<&Map<String, Value>>,
    defaults: &[(String, GqlValue)],
) -> GqlValue {
    match v {
        GqlValue::Var(name) => match vars.and_then(|m| m.get(name)) {
            Some(j) => GqlValue::Json(j.clone()),
            None => defaults
                .iter()
                .find(|(k, _)| k == name)
                .map_or(GqlValue::Null, |(_, d)| d.clone()),
        },
        GqlValue::List(items) => GqlValue::List(
            items
                .iter()
                .map(|i| bind_value(i, vars, defaults))
                .collect(),
        ),
        GqlValue::Object(fields) => GqlValue::Object(
            fields
                .iter()
                .map(|(k, i)| (k.clone(), bind_value(i, vars, defaults)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn arg<'a>(field: &'a Field, name: &str) -> Option<&'a GqlValue> {
    field.args.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

fn string_of(v: &GqlValue) -> Option<String> {
    match v {
        GqlValue::Str(s) => Some(s.clone()),
        GqlValue::Json(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

// ---------------------------------------------------------------- validation

fn sdl_of(t: &TypeRef) -> String {
    match t {
        TypeRef::Named(n) => n.clone(),
        TypeRef::List(i) => format!("[{}]", sdl_of(i)),
        TypeRef::NonNull(i) => format!("{}!", sdl_of(i)),
    }
}

/// Validate `field` selected on the object type `parent`.
fn validate(field: &Field, parent: &str, errors: &mut Vec<String>) {
    if field.name == "__typename" {
        if !field.selection.is_empty() {
            errors.push(
                "Field \"__typename\" must not have a selection since type \"String!\" has no subfields."
                    .to_string(),
            );
        }
        return;
    }
    if parent == QUERY && matches!(field.name.as_str(), "__schema" | "__type") {
        validate_meta(field, errors);
        return;
    }
    let Some(def) = lookup(parent).and_then(|t| t.fields.iter().find(|f| f.name == field.name))
    else {
        errors.push(format!(
            "Cannot query field \"{}\" on type \"{parent}\".",
            field.name
        ));
        return;
    };
    validate_args(field, &format!("{parent}.{}", def.name), def.args, errors);
    let ty = TypeRef::parse(def.ty);
    let named = ty.named();
    let is_object = lookup(named).is_some_and(|t| t.kind == Kind::Object);
    match (is_object, field.selection.is_empty()) {
        (true, true) => errors.push(format!(
            "Field \"{}\" of type \"{}\" must have a selection of subfields. Did you mean \"{} {{ ... }}\"?",
            field.name,
            sdl_of(&ty),
            field.name
        )),
        (false, false) => errors.push(format!(
            "Field \"{}\" must not have a selection since type \"{}\" has no subfields.",
            field.name,
            sdl_of(&ty)
        )),
        (true, false) => {
            for sub in &field.selection {
                validate(sub, named, errors);
            }
        }
        (false, true) => {}
    }
}

/// `__schema` takes no argument, `__type` exactly `name: String!`; both need
/// a selection. The selection itself is projected, not validated.
fn validate_meta(field: &Field, errors: &mut Vec<String>) {
    let (args, ty): (&[(&str, &str)], &str) = if field.name == "__type" {
        (&[("name", "String!")], "__Type")
    } else {
        (&[], "__Schema!")
    };
    validate_args(field, &format!("Query.{}", field.name), args, errors);
    if field.selection.is_empty() {
        errors.push(format!(
            "Field \"{}\" of type \"{ty}\" must have a selection of subfields. Did you mean \"{} {{ ... }}\"?",
            field.name, field.name
        ));
    }
}

fn validate_args(field: &Field, coordinate: &str, defs: &[(&str, &str)], errors: &mut Vec<String>) {
    for (name, value) in &field.args {
        match defs.iter().find(|(n, _)| n == name) {
            None => errors.push(format!(
                "Unknown argument \"{name}\" on field \"{coordinate}\"."
            )),
            Some((_, ty)) => validate_input(value, &TypeRef::parse(ty), errors),
        }
    }
    for (name, ty) in defs {
        if ty.ends_with('!') && !field.args.iter().any(|(n, _)| n == name) {
            errors.push(format!(
                "Field \"{}\" argument \"{name}\" of type \"{ty}\" is required, but it was not provided.",
                field.name
            ));
        }
    }
}

fn is_null(v: &GqlValue) -> bool {
    matches!(v, GqlValue::Null | GqlValue::Json(Value::Null))
}

fn literal(v: &GqlValue) -> String {
    match v {
        GqlValue::Var(n) => format!("${n}"),
        GqlValue::Int(i) => i.to_string(),
        GqlValue::Float(f) => f.to_string(),
        GqlValue::Str(s) => format!("\"{s}\""),
        GqlValue::Bool(b) => b.to_string(),
        GqlValue::Null => "null".into(),
        GqlValue::Enum(e) => e.clone(),
        GqlValue::List(_) => "[...]".into(),
        GqlValue::Object(_) => "{...}".into(),
        GqlValue::Json(j) => j.to_string(),
    }
}

/// Validate an input value against `ty`.
fn validate_input(v: &GqlValue, ty: &TypeRef, errors: &mut Vec<String>) {
    match ty {
        TypeRef::NonNull(inner) => {
            if is_null(v) {
                errors.push(format!(
                    "Expected value of type \"{}\", found null.",
                    sdl_of(ty)
                ));
            } else {
                validate_input(v, inner, errors);
            }
        }
        _ if is_null(v) => {}
        TypeRef::List(inner) => match v {
            GqlValue::List(items) => items.iter().for_each(|i| validate_input(i, inner, errors)),
            GqlValue::Json(Value::Array(items)) => items
                .iter()
                .for_each(|i| validate_input(&GqlValue::Json(i.clone()), inner, errors)),
            single => validate_input(single, inner, errors),
        },
        TypeRef::Named(name) => validate_named(v, name, errors),
    }
}

fn validate_named(v: &GqlValue, name: &str, errors: &mut Vec<String>) {
    let Some(def) = lookup(name) else {
        return;
    };
    match def.kind {
        Kind::Enum => match v {
            GqlValue::Enum(e) | GqlValue::Json(Value::String(e)) => {
                if !def.enum_values.contains(&e.as_str()) {
                    errors.push(format!("Value \"{e}\" does not exist in \"{name}\" enum."));
                }
            }
            other => errors.push(format!(
                "Enum \"{name}\" cannot represent non-enum value: {}.",
                literal(other)
            )),
        },
        Kind::InputObject => {
            let given: Vec<(String, GqlValue)> = match v {
                GqlValue::Object(fields) => fields.clone(),
                GqlValue::Json(Value::Object(m)) => m
                    .iter()
                    .map(|(k, j)| (k.clone(), GqlValue::Json(j.clone())))
                    .collect(),
                other => {
                    errors.push(format!(
                        "Expected value of type \"{name}\", found {}.",
                        literal(other)
                    ));
                    return;
                }
            };
            for (k, val) in &given {
                match def.fields.iter().find(|f| f.name == k) {
                    None => {
                        errors.push(format!("Field \"{k}\" is not defined by type \"{name}\"."))
                    }
                    Some(fd) => validate_input(val, &TypeRef::parse(fd.ty), errors),
                }
            }
            for fd in def.fields {
                if fd.ty.ends_with('!') && !given.iter().any(|(k, _)| k == fd.name) {
                    errors.push(format!(
                        "Field \"{name}.{}\" of required type \"{}\" was not provided.",
                        fd.name, fd.ty
                    ));
                }
            }
        }
        Kind::Scalar => {
            let ok = match (name, v) {
                ("ID", GqlValue::Str(_) | GqlValue::Int(_)) => true,
                ("ID", GqlValue::Json(Value::String(_) | Value::Number(_))) => true,
                ("String", GqlValue::Str(_) | GqlValue::Json(Value::String(_))) => true,
                ("Int", GqlValue::Int(i)) => i32::try_from(*i).is_ok(),
                ("Int", GqlValue::Json(Value::Number(n))) => {
                    n.as_i64().is_some_and(|i| i32::try_from(i).is_ok())
                }
                ("Float", GqlValue::Int(_) | GqlValue::Float(_)) => true,
                ("Float", GqlValue::Json(Value::Number(_))) => true,
                ("Boolean", GqlValue::Bool(_) | GqlValue::Json(Value::Bool(_))) => true,
                ("ID" | "String" | "Int" | "Float" | "Boolean", _) => false,
                // A custom scalar takes any literal.
                _ => true,
            };
            if !ok {
                errors.push(format!("{name} cannot represent value: {}", literal(v)));
            }
        }
        Kind::Object => errors.push(format!("\"{name}\" is not an input type.")),
    }
}

// ---------------------------------------------------------------- projection

/// Project an introspection document onto a selection: each selected field
/// is looked up by name (unknown fields answer `null`) under its response
/// key; arrays are projected element-wise.
fn project(value: &Value, selection: &[Field]) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(|i| project(i, selection)).collect()),
        Value::Object(obj) if !selection.is_empty() => {
            let mut out = Map::new();
            for f in selection {
                let v = obj.get(&f.name).unwrap_or(&Value::Null);
                out.insert(f.key().to_string(), project(v, &f.selection));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn run(query: &str) -> (StatusCode, Value) {
        execute(&json!({ "query": query }))
    }

    #[test]
    fn typename_is_query() {
        let (s, b) = run("{ __typename }");
        assert_eq!(s, StatusCode::OK);
        assert_eq!(b, json!({ "data": { "__typename": "Query" } }));
    }

    #[test]
    fn schema_lists_the_grid_root_field() {
        let (s, b) = run("{ __schema { queryType { fields { name } } } }");
        assert_eq!(s, StatusCode::OK);
        assert_eq!(
            b["data"]["__schema"]["queryType"]["fields"],
            json!([{ "name": "grid" }])
        );
    }

    #[test]
    fn a_grid_query_answers_not_found() {
        let (s, b) = run(r#"{ grid { getTopology(key: "ep-x") { key } } }"#);
        assert_eq!(s, StatusCode::OK);
        assert_eq!(b["data"], Value::Null);
        assert_eq!(b["errors"][0]["message"], "404: Not Found");
        assert_eq!(b["errors"][0]["path"], json!(["grid", "getTopology"]));
        let (_, b) = run(
            "{ grid { searchMonitoringEntities(where:{topologyKey:\"ep-none\",entityType:\"users\",status:FAILED}, first:5) { totalCount edges { node { entityId } } } } }",
        );
        assert_eq!(b["data"], Value::Null);
        assert_eq!(b["errors"][0]["message"], "404: Not Found");
        // The namespace itself resolves.
        let (_, b) = run("{ grid { __typename } }");
        assert_eq!(
            b,
            json!({ "data": { "grid": { "__typename": "GridQueries" } } })
        );
    }

    #[test]
    fn an_enum_value_outside_the_enum_is_a_validation_error() {
        let (s, b) = run(
            "{ grid { searchMonitoringEntities(where:{topologyKey:\"ep-none\",entityType:\"users\",status:BOGUS}, first:5) { totalCount } } }",
        );
        assert_eq!(s, StatusCode::OK);
        assert!(b.get("data").is_none());
        assert_eq!(
            b["errors"][0]["message"],
            "Value \"BOGUS\" does not exist in \"GridMonitoringListStatus\" enum."
        );
        // Through a variable too.
        let (_, b) = execute(&json!({
            "query": "query($s: GridMonitoringListStatus!) { grid { searchMonitoringEntities(where:{topologyKey:\"k\", status:$s}) { totalCount } } }",
            "variables": { "s": "NOPE" },
        }));
        assert_eq!(
            b["errors"][0]["message"],
            "Value \"NOPE\" does not exist in \"GridMonitoringListStatus\" enum."
        );
        let (_, b) = run(
            "{ grid { searchMonitoringEntities(where:{topologyKey:\"k\", status:\"FAILED\"}) { totalCount } } }",
        );
        assert!(b["errors"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("Enum \"GridMonitoringListStatus\" cannot represent non-enum value"));
    }

    #[test]
    fn validation_reports_unknown_and_missing_things() {
        for (q, want) in [
            ("{ nope }", "Cannot query field \"nope\" on type \"Query\"."),
            ("{ grid { nope } }", "Cannot query field \"nope\" on type \"GridQueries\"."),
            ("{ grid }", "must have a selection of subfields"),
            (
                "{ grid { getTopology { key } } }",
                "Field \"getTopology\" argument \"key\" of type \"ID!\" is required, but it was not provided.",
            ),
            (
                "{ grid { getTopology(key: \"k\", x: 1) { key } } }",
                "Unknown argument \"x\" on field \"GridQueries.getTopology\".",
            ),
            (
                "{ grid { getTopology(key: \"k\") { key { a } } } }",
                "must not have a selection",
            ),
            (
                "{ grid { searchMonitoringEntities(where:{status:ALL}) { totalCount } } }",
                "Field \"GridMonitoringEntityWhereInput.topologyKey\" of required type \"ID!\" was not provided.",
            ),
            (
                "{ grid { searchMonitoringEntities(where:{topologyKey:\"k\", status:ALL, x:1}) { totalCount } } }",
                "Field \"x\" is not defined by type \"GridMonitoringEntityWhereInput\".",
            ),
            (
                "{ grid { searchMonitoringEntities(where:{topologyKey:\"k\", status:ALL}, first:\"5\") { totalCount } } }",
                "Int cannot represent value: \"5\"",
            ),
            (
                "{ grid { getTopology(key: null) { key } } }",
                "Expected value of type \"ID!\", found null.",
            ),
            ("{ __type { name } }", "argument \"name\""),
            ("{ __schema }", "must have a selection of subfields"),
        ] {
            let (s, b) = run(q);
            assert_eq!(s, StatusCode::OK, "{q}");
            assert!(b.get("data").is_none(), "{q}");
            let msgs: Vec<&str> = b["errors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["message"].as_str().unwrap())
                .collect();
            assert!(msgs.iter().any(|m| m.contains(want)), "{q}: {msgs:?}");
        }
    }

    #[test]
    fn type_introspection_projects_the_selection() {
        let (_, b) = run(
            "{ t: __type(name:\"GridMonitoringListStatus\") { kind enumValues { name } } none: __type(name:\"X\") { name } }",
        );
        assert_eq!(b["data"]["t"]["kind"], "ENUM");
        assert_eq!(
            b["data"]["t"]["enumValues"],
            json!([{"name":"ALL"},{"name":"FAILED"},{"name":"IN_PROGRESS"},{"name":"SYNCED"}])
        );
        assert_eq!(b["data"]["none"], Value::Null);
        let (_, b) = run(
            "{ __type(name:\"GridMonitoringEntityWhereInput\") { inputFields { name type { kind name ofType { kind name } } } } }",
        );
        assert_eq!(
            b["data"]["__type"]["inputFields"][0],
            json!({"name":"topologyKey","type":{"kind":"NON_NULL","name":null,"ofType":{"kind":"SCALAR","name":"ID"}}})
        );
        let (_, b) = execute(&json!({
            "query": "query($n: String!) { __type(name: $n) { name __typename } }",
            "variables": { "n": "GridQueries" },
        }));
        assert_eq!(
            b["data"]["__type"],
            json!({"name":"GridQueries","__typename":"__Type"})
        );
    }

    #[test]
    fn malformed_requests_are_bad_requests() {
        let (s, b) = execute(&json!({}));
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(b["errors"][0]["message"], "Must provide query string.");
        let (s, _) = run("{ grid {");
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) = run("mutation { x }");
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }
}
