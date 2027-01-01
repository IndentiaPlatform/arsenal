//! Schema, validation and execution for the hand-written GraphQL endpoints.
//!
//! A [`Schema`] is a table of object types whose fields name their type as a
//! GraphQL type reference (`"String!"`, `"[Tag!]"`, `"StoredPackage"`) and
//! list their arguments; a name that is not an object type is a scalar.
//! Requests are validated against it (unknown fields and arguments, missing
//! required arguments, sub-selections), then executed through a
//! [`Resolver`]. Connections (`totalCount`, `edges{cursor node}`,
//! `pageInfo`) and `__typename`/`__schema`/`__type` are answered here, so a
//! resolver only produces nodes.
//!
//! Errors follow the observed OneModel shape: request-level ones answer
//! `{"errors":[..],"data":null}`; a field error nulls the field and adds an
//! entry with its `path` (and `extensions`); a [`FieldError::fatal`] one
//! (argument validation) answers `data:null`, as the original does.

use std::collections::{BTreeMap, HashMap};

use base64::Engine;
use futures::future::BoxFuture;
use futures::FutureExt;
use serde_json::{json, Map, Value};

use super::parser::{Document, Field, GValue, OpKind, Selection};

/// One argument of a field: `ty` ends with `!` when it is required.
#[derive(Debug, Clone, Copy)]
pub struct ArgDef {
    pub name: &'static str,
    pub ty: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct FieldDef {
    pub name: &'static str,
    pub ty: &'static str,
    pub args: &'static [ArgDef],
}

#[derive(Debug, Clone)]
pub struct TypeDef {
    pub name: String,
    pub fields: Vec<FieldDef>,
}

/// Wording of validation errors: the OneModel gateway (gqlgen) or a
/// graphql-js server (the deprecated metadata endpoint).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MessageStyle {
    #[default]
    Gqlgen,
    GraphqlJs,
}

/// The object types of an endpoint; `query` names the root type.
#[derive(Debug, Clone)]
pub struct Schema {
    pub query: &'static str,
    pub types: BTreeMap<String, TypeDef>,
    pub style: MessageStyle,
}

/// Shorthand for a field definition.
pub const fn f(name: &'static str, ty: &'static str, args: &'static [ArgDef]) -> FieldDef {
    FieldDef { name, ty, args }
}

/// Shorthand for an argument definition.
pub const fn a(name: &'static str, ty: &'static str) -> ArgDef {
    ArgDef { name, ty }
}

/// The paging arguments of a connection field.
pub const PAGING: [ArgDef; 2] = [a("first", "Int"), a("after", "String")];

/// The named type of a type reference: `[Tag!]!` → `Tag`.
pub fn named(ty: &str) -> &str {
    ty.trim_matches(|c| matches!(c, '[' | ']' | '!'))
}

impl Schema {
    pub fn new(query: &'static str) -> Self {
        let mut s = Self {
            query,
            types: BTreeMap::new(),
            style: MessageStyle::default(),
        };
        s.add(
            "PageInfo",
            &[
                f("hasNextPage", "Boolean!", &[]),
                f("hasPreviousPage", "Boolean!", &[]),
                f("startCursor", "String", &[]),
                f("endCursor", "String", &[]),
            ],
        );
        s
    }

    pub fn add(&mut self, name: &str, fields: &[FieldDef]) {
        self.types.insert(
            name.to_string(),
            TypeDef {
                name: name.to_string(),
                fields: fields.to_vec(),
            },
        );
    }

    /// Add `<Node>Connection` and `<Node>Edge` for `node`.
    pub fn add_connection(&mut self, conn: &'static str, edge: &'static str, node: &'static str) {
        self.add(
            conn,
            &[
                f("totalCount", "Int!", &[]),
                f("edges", edge, &[]),
                f("pageInfo", "PageInfo!", &[]),
            ],
        );
        self.add(
            named(edge),
            &[f("cursor", "String!", &[]), f("node", node, &[])],
        );
    }

    fn field(&self, ty: &str, name: &str) -> Option<&FieldDef> {
        self.types.get(ty)?.fields.iter().find(|f| f.name == name)
    }

    fn is_object(&self, ty: &str) -> bool {
        self.types.contains_key(ty)
    }
}

// ------------------------------------------------------------- errors -----

/// One entry of the response's `errors`.
#[derive(Debug, Clone, PartialEq)]
pub struct GqlError {
    pub message: String,
    pub path: Vec<Value>,
    pub extensions: Option<Value>,
}

impl GqlError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: Vec::new(),
            extensions: None,
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("message".into(), Value::String(self.message.clone()));
        if !self.path.is_empty() {
            m.insert("path".into(), Value::Array(self.path.clone()));
        }
        if let Some(ext) = &self.extensions {
            m.insert("extensions".into(), ext.clone());
        }
        Value::Object(m)
    }
}

/// A resolver's failure.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldError {
    pub message: String,
    pub extensions: Option<Value>,
    /// Argument validation: the whole response answers `data:null`.
    pub fatal: bool,
}

impl FieldError {
    /// A field error: the field is `null`.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            extensions: None,
            fatal: false,
        }
    }

    /// An argument validation error: `data:null`.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            fatal: true,
            ..Self::new(message)
        }
    }

    /// Tag the error with the backing service (`extensions.serviceName`).
    pub fn service(mut self, name: &str) -> Self {
        self.extensions = Some(json!({ "serviceName": name }));
        self
    }
}

// ------------------------------------------------------------ results -----

/// One page of a connection: `items` start at `offset` of `total`.
#[derive(Debug, Clone)]
pub struct Connection<O> {
    pub total: i64,
    pub offset: usize,
    pub items: Vec<O>,
    pub has_next: bool,
}

impl<O> Connection<O> {
    /// The `page` of `all` (already filtered and ordered).
    pub fn page(all: Vec<O>, page: Page) -> Self {
        let total = all.len();
        let items: Vec<O> = all.into_iter().skip(page.offset).take(page.limit).collect();
        let has_next = page.offset + items.len() < total;
        Self {
            total: total as i64,
            offset: page.offset,
            items,
            has_next,
        }
    }
}

/// What a resolver produces for one field.
pub enum Out<O> {
    Value(Value),
    Object(O),
    List(Vec<O>),
    Connection(Connection<O>),
}

impl<O> Out<O> {
    pub fn null() -> Self {
        Self::Value(Value::Null)
    }

    pub fn opt(o: Option<O>) -> Self {
        o.map_or(Self::Value(Value::Null), Self::Object)
    }
}

/// Resolves the fields of the objects of one endpoint.
pub trait Resolver: Send + Sync {
    type Obj: Send + Sync;

    fn type_name(&self, obj: &Self::Obj) -> &'static str;

    fn resolve<'a>(
        &'a self,
        obj: &'a Self::Obj,
        field: &'a str,
        args: &'a Map<String, Value>,
    ) -> BoxFuture<'a, Result<Out<Self::Obj>, FieldError>>;
}

// ------------------------------------------------------------- paging -----

/// Offset and size of a requested page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub offset: usize,
    pub limit: usize,
}

const CURSOR_PREFIX: &str = "cursor:";

pub fn cursor(index: usize) -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("{CURSOR_PREFIX}{index}"))
}

pub fn decode_cursor(c: &str) -> Option<usize> {
    let raw = base64::engine::general_purpose::STANDARD.decode(c).ok()?;
    String::from_utf8(raw)
        .ok()?
        .strip_prefix(CURSOR_PREFIX)?
        .parse()
        .ok()
}

/// `first`/`after` of `args`: `first` in `1..=max` (default `default`), an
/// `after` cursor continues behind the item it names.
pub fn page(args: &Map<String, Value>, default: usize, max: i64) -> Result<Page, FieldError> {
    let limit = match args.get("first") {
        None | Some(Value::Null) => default,
        Some(v) => {
            let n = v
                .as_i64()
                .ok_or_else(|| FieldError::invalid("first: must be an integer"))?;
            if n < 1 {
                return Err(FieldError::invalid("first: must be 1 or greater"));
            }
            if n > max {
                return Err(FieldError::invalid(format!("first: must be {max} or less")));
            }
            n as usize
        }
    };
    let offset = match args.get("after") {
        None | Some(Value::Null) => 0,
        Some(Value::String(c)) => {
            decode_cursor(c).ok_or_else(|| FieldError::invalid("after: invalid cursor"))? + 1
        }
        Some(_) => return Err(FieldError::invalid("after: invalid cursor")),
    };
    Ok(Page { offset, limit })
}

// ---------------------------------------------------------- variables -----

fn to_json(v: &GValue, vars: &Map<String, Value>) -> Value {
    match v {
        GValue::Null => Value::Null,
        GValue::Bool(b) => Value::Bool(*b),
        GValue::Int(i) => json!(i),
        GValue::Float(x) => json!(x),
        GValue::Str(s) | GValue::Enum(s) => Value::String(s.clone()),
        GValue::List(items) => Value::Array(items.iter().map(|i| to_json(i, vars)).collect()),
        GValue::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), to_json(v, vars)))
                .collect(),
        ),
        GValue::Var(n) => vars.get(n).cloned().unwrap_or(Value::Null),
    }
}

fn args_of(field: &Field, vars: &Map<String, Value>) -> Map<String, Value> {
    field
        .args
        .iter()
        .filter(|(_, v)| !matches!(v, GValue::Var(n) if !vars.contains_key(n)))
        .map(|(k, v)| (k.clone(), to_json(v, vars)))
        .collect()
}

/// Whether `@skip`/`@include` keep a selection.
fn included(dirs: &[super::parser::Directive], vars: &Map<String, Value>) -> bool {
    dirs.iter().all(|d| {
        let cond = d
            .args
            .iter()
            .find(|(n, _)| n == "if")
            .map(|(_, v)| to_json(v, vars) == Value::Bool(true));
        match d.name.as_str() {
            "skip" => cond != Some(true),
            "include" => cond != Some(false),
            _ => true,
        }
    })
}

/// The fields of `sel` on an object of type `ty`, fragments expanded.
fn collect<'d>(
    doc: &'d Document,
    sel: &'d [Selection],
    ty: Option<&str>,
    vars: &Map<String, Value>,
    out: &mut Vec<&'d Field>,
) {
    for s in sel {
        match s {
            Selection::Field(f) if included(&f.directives, vars) => out.push(f),
            Selection::Field(_) => {}
            Selection::Spread(name, dirs) => {
                if let Some(fr) = doc.fragments.get(name) {
                    if included(dirs, vars) && ty.is_none_or(|t| fr.on == t) {
                        collect(doc, &fr.selection, ty, vars, out);
                    }
                }
            }
            Selection::Inline(on, dirs, inner) => {
                if included(dirs, vars) && on.as_deref().zip(ty).is_none_or(|(o, t)| o == t) {
                    collect(doc, inner, ty, vars, out);
                }
            }
        }
    }
}

// --------------------------------------------------------- validation -----

/// Deepest field nesting a query may reach once fragments are expanded.
pub const MAX_DEPTH: usize = 64;
/// Most field selections a query may expand to (fragments counted once per
/// spread), so a fan-out of fragment spreads cannot make validation or
/// execution exponential.
pub const MAX_FIELDS: usize = 10_000;

/// The walk state of [`validate`]: the fragments being expanded (a cycle
/// is refused, as the GraphQL spec requires, instead of recursing until
/// the stack overflows and aborts the process), the current depth and the
/// number of fields seen. `stopped` ends the walk after a limit error.
#[derive(Default)]
struct Walk<'d> {
    spreads: Vec<&'d str>,
    depth: usize,
    fields: usize,
    stopped: bool,
}

impl Walk<'_> {
    fn stop(&mut self, errors: &mut Vec<GqlError>, message: String) {
        errors.push(GqlError::new(message));
        self.stopped = true;
    }
}

fn validate(
    schema: &Schema,
    doc: &Document,
    sel: &[Selection],
    ty: &str,
    errors: &mut Vec<GqlError>,
) {
    validate_in(schema, doc, sel, ty, errors, &mut Walk::default());
}

fn validate_in<'d>(
    schema: &Schema,
    doc: &'d Document,
    sel: &'d [Selection],
    ty: &str,
    errors: &mut Vec<GqlError>,
    walk: &mut Walk<'d>,
) {
    for s in sel {
        if walk.stopped {
            return;
        }
        match s {
            Selection::Field(fd) => {
                walk.fields += 1;
                if walk.fields > MAX_FIELDS {
                    walk.stop(
                        errors,
                        format!("Query is too complex: more than {MAX_FIELDS} fields."),
                    );
                    return;
                }
                validate_field(schema, doc, fd, ty, errors, walk)
            }
            Selection::Spread(name, _) => match doc.fragments.get_key_value(name) {
                Some((key, fr)) => {
                    if walk.spreads.contains(&key.as_str()) {
                        walk.stop(
                            errors,
                            format!("Cannot spread fragment \"{name}\" within itself."),
                        );
                        return;
                    }
                    walk.spreads.push(key.as_str());
                    validate_in(schema, doc, &fr.selection, &fr.on, errors, walk);
                    walk.spreads.pop();
                }
                None => errors.push(GqlError::new(format!("Unknown fragment \"{name}\"."))),
            },
            Selection::Inline(on, _, inner) => validate_in(
                schema,
                doc,
                inner,
                on.as_deref().unwrap_or(ty),
                errors,
                walk,
            ),
        }
    }
}

fn validate_field<'d>(
    schema: &Schema,
    doc: &'d Document,
    fd: &'d Field,
    ty: &str,
    errors: &mut Vec<GqlError>,
    walk: &mut Walk<'d>,
) {
    if fd.name == "__typename"
        || (ty == schema.query && matches!(fd.name.as_str(), "__schema" | "__type"))
    {
        return;
    }
    let Some(def) = schema.field(ty, &fd.name) else {
        errors.push(GqlError::new(format!(
            "Cannot query field \"{}\" on type \"{ty}\".",
            fd.name
        )));
        return;
    };
    for (arg, _) in &fd.args {
        if !def.args.iter().any(|a| a.name == arg) {
            errors.push(GqlError::new(format!(
                "Unknown argument \"{arg}\" on field \"{ty}.{}\".",
                fd.name
            )));
        }
    }
    for req in def.args.iter().filter(|a| a.ty.ends_with('!')) {
        if !fd.args.iter().any(|(n, _)| n == req.name) {
            errors.push(GqlError::new(missing_argument(schema.style, &fd.name, req)));
        }
    }
    let inner = named(def.ty);
    if schema.is_object(inner) {
        if fd.selection.is_empty() {
            errors.push(GqlError::new(format!(
                "Field \"{}\" of type \"{}\" must have a selection of subfields. Did you mean \"{} {{ ... }}\"?",
                fd.name, def.ty, fd.name
            )));
        } else {
            walk.depth += 1;
            if walk.depth > MAX_DEPTH {
                walk.stop(
                    errors,
                    format!("Query is too deep: more than {MAX_DEPTH} nested fields."),
                );
            } else {
                validate_in(schema, doc, &fd.selection, inner, errors, walk);
            }
            walk.depth -= 1;
        }
    } else if !fd.selection.is_empty() {
        errors.push(GqlError::new(format!(
            "Field \"{}\" must not have a selection since type \"{}\" has no subfields.",
            fd.name, def.ty
        )));
    }
}

/// The message of a required argument left out.
pub fn missing_argument(style: MessageStyle, field: &str, arg: &ArgDef) -> String {
    match style {
        MessageStyle::Gqlgen => format!(
            "argument: {} is required on field: {field} but missing",
            arg.name
        ),
        MessageStyle::GraphqlJs => format!(
            "Field \"{field}\" argument \"{}\" of type \"{}\" is required, but it was not provided.",
            arg.name, arg.ty
        ),
    }
}

// ------------------------------------------------------ introspection -----

fn type_ref(ty: &str, schema: &Schema) -> Value {
    if let Some(inner) = ty.strip_suffix('!') {
        return json!({"kind": "NON_NULL", "name": null, "ofType": type_ref(inner, schema)});
    }
    if let Some(inner) = ty.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        return json!({"kind": "LIST", "name": null, "ofType": type_ref(inner, schema)});
    }
    let kind = if schema.is_object(ty) {
        "OBJECT"
    } else {
        "SCALAR"
    };
    json!({"kind": kind, "name": ty, "ofType": null})
}

fn type_json(schema: &Schema, name: &str) -> Value {
    match schema.types.get(name) {
        Some(t) => json!({
            "kind": "OBJECT", "name": t.name, "description": null,
            "fields": t.fields.iter().map(|fd| json!({
                "name": fd.name, "description": null,
                "args": fd.args.iter().map(|a| json!({
                    "name": a.name, "description": null,
                    "type": type_ref(a.ty, schema), "defaultValue": null,
                })).collect::<Vec<_>>(),
                "type": type_ref(fd.ty, schema),
                "isDeprecated": false, "deprecationReason": null,
            })).collect::<Vec<_>>(),
            "interfaces": [], "possibleTypes": null, "enumValues": null, "inputFields": null,
        }),
        None => json!({
            "kind": "SCALAR", "name": name, "description": null, "fields": null,
            "interfaces": null, "possibleTypes": null, "enumValues": null, "inputFields": null,
        }),
    }
}

/// The `__schema` object.
pub fn introspection(schema: &Schema) -> Value {
    let mut names: Vec<String> = schema.types.keys().cloned().collect();
    let mut scalars: Vec<&str> = vec!["String", "Int", "Boolean", "Float", "ID"];
    for t in schema.types.values() {
        for fd in &t.fields {
            let n = named(fd.ty);
            if !schema.is_object(n) && !scalars.contains(&n) {
                scalars.push(n);
            }
        }
    }
    names.extend(scalars.iter().map(|s| s.to_string()));
    json!({
        "queryType": type_json(schema, schema.query),
        "mutationType": null,
        "subscriptionType": null,
        "directives": [],
        "types": names.iter().map(|n| type_json(schema, n)).collect::<Vec<_>>(),
    })
}

/// Project a JSON value through a selection (introspection objects).
fn project(doc: &Document, v: &Value, sel: &[Selection], vars: &Map<String, Value>) -> Value {
    match v {
        Value::Array(items) => {
            Value::Array(items.iter().map(|i| project(doc, i, sel, vars)).collect())
        }
        Value::Object(obj) if !sel.is_empty() => {
            let mut fields = Vec::new();
            collect(doc, sel, None, vars, &mut fields);
            let mut out = Map::new();
            for fd in fields {
                let val = obj.get(&fd.name).cloned().unwrap_or(Value::Null);
                out.insert(
                    fd.key().to_string(),
                    project(doc, &val, &fd.selection, vars),
                );
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

// ---------------------------------------------------------- execution -----

struct Exec<'a, R: Resolver> {
    schema: &'a Schema,
    doc: &'a Document,
    vars: Map<String, Value>,
    resolver: &'a R,
    errors: std::sync::Mutex<Vec<GqlError>>,
    fatal: std::sync::atomic::AtomicBool,
}

impl<'a, R: Resolver> Exec<'a, R> {
    fn push(&self, e: GqlError) {
        self.errors.lock().expect("errors lock").push(e);
    }

    fn object<'s>(
        &'s self,
        obj: &'s R::Obj,
        sel: &'s [Selection],
        path: Vec<Value>,
    ) -> BoxFuture<'s, Value> {
        async move {
            let ty = self.resolver.type_name(obj);
            let mut fields = Vec::new();
            collect(self.doc, sel, Some(ty), &self.vars, &mut fields);
            let mut out = Map::new();
            for fd in fields {
                let mut p = path.clone();
                p.push(Value::String(fd.key().to_string()));
                let v = match fd.name.as_str() {
                    "__typename" => Value::String(ty.to_string()),
                    "__schema" if ty == self.schema.query => project(
                        self.doc,
                        &introspection(self.schema),
                        &fd.selection,
                        &self.vars,
                    ),
                    "__type" if ty == self.schema.query => {
                        let args = args_of(fd, &self.vars);
                        let name = args.get("name").and_then(Value::as_str).unwrap_or("");
                        if self.schema.types.contains_key(name)
                            || matches!(name, "String" | "Int" | "Boolean" | "Float" | "ID")
                        {
                            project(
                                self.doc,
                                &type_json(self.schema, name),
                                &fd.selection,
                                &self.vars,
                            )
                        } else {
                            Value::Null
                        }
                    }
                    _ => self.field(obj, fd, p).await,
                };
                if self.fatal.load(std::sync::atomic::Ordering::SeqCst) {
                    return Value::Null;
                }
                out.insert(fd.key().to_string(), v);
            }
            Value::Object(out)
        }
        .boxed()
    }

    async fn field(&self, obj: &R::Obj, fd: &Field, path: Vec<Value>) -> Value {
        let args = args_of(fd, &self.vars);
        match self.resolver.resolve(obj, &fd.name, &args).await {
            Ok(out) => self.render(out, &fd.selection, path).await,
            Err(e) => {
                if e.fatal {
                    self.fatal.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                self.push(GqlError {
                    message: e.message,
                    path: if e.fatal { Vec::new() } else { path },
                    extensions: e.extensions,
                });
                Value::Null
            }
        }
    }

    async fn render(&self, out: Out<R::Obj>, sel: &[Selection], path: Vec<Value>) -> Value {
        match out {
            Out::Value(v) => v,
            Out::Object(o) => self.object(&o, sel, path).await,
            Out::List(items) => {
                let mut arr = Vec::with_capacity(items.len());
                for (i, o) in items.iter().enumerate() {
                    let mut p = path.clone();
                    p.push(json!(i));
                    arr.push(self.object(o, sel, p).await);
                }
                Value::Array(arr)
            }
            Out::Connection(c) => self.connection(c, sel, path).await,
        }
    }

    async fn connection(
        &self,
        c: Connection<R::Obj>,
        sel: &[Selection],
        path: Vec<Value>,
    ) -> Value {
        let mut fields = Vec::new();
        collect(self.doc, sel, None, &self.vars, &mut fields);
        let mut out = Map::new();
        for fd in fields {
            let v = match fd.name.as_str() {
                "totalCount" => json!(c.total),
                "pageInfo" => {
                    let info = json!({
                        "hasNextPage": c.has_next,
                        "hasPreviousPage": c.offset > 0,
                        "startCursor": (!c.items.is_empty()).then(|| cursor(c.offset)),
                        "endCursor": (!c.items.is_empty()).then(|| cursor(c.offset + c.items.len() - 1)),
                    });
                    project(self.doc, &info, &fd.selection, &self.vars)
                }
                "edges" => {
                    let mut edges = Vec::with_capacity(c.items.len());
                    for (i, node) in c.items.iter().enumerate() {
                        let mut edge_fields = Vec::new();
                        collect(self.doc, &fd.selection, None, &self.vars, &mut edge_fields);
                        let mut edge = Map::new();
                        for ef in edge_fields {
                            let v = match ef.name.as_str() {
                                "cursor" => Value::String(cursor(c.offset + i)),
                                "node" => {
                                    let mut p = path.clone();
                                    p.extend([json!(fd.key()), json!(i), json!(ef.key())]);
                                    self.object(node, &ef.selection, p).await
                                }
                                _ => Value::Null,
                            };
                            edge.insert(ef.key().to_string(), v);
                        }
                        edges.push(Value::Object(edge));
                    }
                    Value::Array(edges)
                }
                _ => Value::Null,
            };
            out.insert(fd.key().to_string(), v);
        }
        Value::Object(out)
    }
}

/// A GraphQL request body.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub variables: Option<Value>,
    #[serde(default)]
    pub operation_name: Option<String>,
}

fn failed(errors: Vec<GqlError>) -> Value {
    json!({
        "errors": errors.iter().map(GqlError::to_json).collect::<Vec<_>>(),
        "data": null,
    })
}

/// Execute `req` against `schema` from the root object `root`.
pub async fn execute<R: Resolver>(
    schema: &Schema,
    resolver: &R,
    root: R::Obj,
    req: Request,
) -> Value {
    let Some(query) = req.query.filter(|q| !q.trim().is_empty()) else {
        return failed(vec![GqlError::new("no operation provided")]);
    };
    let doc = match super::parser::parse(&query) {
        Ok(d) => d,
        Err(e) => return failed(vec![GqlError::new(e)]),
    };
    let op = match req.operation_name.as_deref().filter(|n| !n.is_empty()) {
        Some(name) => doc
            .operations
            .iter()
            .find(|o| o.name.as_deref() == Some(name)),
        None if doc.operations.len() == 1 => doc.operations.first(),
        None => None,
    };
    let Some(op) = op else {
        let msg = match req.operation_name {
            Some(n) if !n.is_empty() => format!("operation {n} not found"),
            _ => "operation name is required when the document has several operations".into(),
        };
        return failed(vec![GqlError::new(msg)]);
    };
    if op.kind != OpKind::Query {
        return failed(vec![GqlError::new("only query operations are supported")]);
    }
    let mut vars = match req.variables {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for v in &op.vars {
        if !vars.contains_key(&v.name) {
            if let Some(d) = &v.default {
                vars.insert(v.name.clone(), to_json(d, &Map::new()));
            }
        }
    }
    let mut errors = Vec::new();
    validate(schema, &doc, &op.selection, schema.query, &mut errors);
    if !errors.is_empty() {
        return failed(errors);
    }
    let exec = Exec {
        schema,
        doc: &doc,
        vars,
        resolver,
        errors: std::sync::Mutex::new(Vec::new()),
        fatal: std::sync::atomic::AtomicBool::new(false),
    };
    let data = exec.object(&root, &op.selection, Vec::new()).await;
    let errors = exec.errors.into_inner().unwrap_or_default();
    if exec.fatal.into_inner() {
        return failed(errors);
    }
    let mut out = Map::new();
    out.insert("data".into(), data);
    if !errors.is_empty() {
        out.insert(
            "errors".into(),
            Value::Array(errors.iter().map(GqlError::to_json).collect()),
        );
    }
    Value::Object(out)
}

/// A string argument (`None` when absent or `null`).
pub fn arg_str<'a>(args: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str)
}

/// A list-of-strings argument (a single string counts as a one-item list).
pub fn arg_strs(args: &Map<String, Value>, name: &str) -> Option<Vec<String>> {
    match args.get(name)? {
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        ),
        Value::String(s) => Some(vec![s.clone()]),
        _ => None,
    }
}

/// An input-object argument, checked against its allowed `keys`.
pub fn arg_object<'a>(
    args: &'a Map<String, Value>,
    name: &str,
    input_type: &str,
    keys: &[&str],
) -> Result<Option<&'a Map<String, Value>>, FieldError> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => {
            if let Some(k) = m.keys().find(|k| !keys.contains(&k.as_str())) {
                return Err(FieldError::invalid(format!(
                    "Field \"{k}\" is not defined by type \"{input_type}\"."
                )));
            }
            Ok(Some(m))
        }
        Some(_) => Err(FieldError::invalid(format!(
            "Expected value of type \"{input_type}\"."
        ))),
    }
}

/// Group-by helper keeping first-seen order.
pub fn group_by<T, K: std::hash::Hash + Eq + Clone>(
    items: Vec<T>,
    key: impl Fn(&T) -> K,
) -> Vec<(K, Vec<T>)> {
    let mut index: HashMap<K, usize> = HashMap::new();
    let mut out: Vec<(K, Vec<T>)> = Vec::new();
    for item in items {
        let k = key(&item);
        match index.get(&k) {
            Some(&i) => out[i].1.push(item),
            None => {
                index.insert(k.clone(), out.len());
                out.push((k, vec![item]));
            }
        }
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    /// A toy schema: `Query.items(first, after, where: Filter!)` over numbers,
    /// `Query.item(n: Int!)` failing for `0`.
    struct Toy;

    fn toy_schema() -> Schema {
        const ITEMS_ARGS: [ArgDef; 3] = [
            a("first", "Int"),
            a("after", "String"),
            a("where", "Filter!"),
        ];
        const ITEM_ARGS: [ArgDef; 1] = [a("n", "Int!")];
        let mut s = Schema::new("Query");
        s.add(
            "Query",
            &[
                f("items", "ItemConnection", &ITEMS_ARGS),
                f("item", "Item", &ITEM_ARGS),
            ],
        );
        s.add("Item", &[f("n", "Int!", &[]), f("next", "Item", &[])]);
        s.add_connection("ItemConnection", "[ItemEdge!]!", "Item!");
        s
    }

    enum ToyObj {
        Root,
        Item(i64),
    }

    impl Resolver for Toy {
        type Obj = ToyObj;
        fn type_name(&self, obj: &ToyObj) -> &'static str {
            match obj {
                ToyObj::Root => "Query",
                ToyObj::Item(_) => "Item",
            }
        }
        fn resolve<'a>(
            &'a self,
            obj: &'a ToyObj,
            field: &'a str,
            args: &'a Map<String, Value>,
        ) -> BoxFuture<'a, Result<Out<ToyObj>, FieldError>> {
            async move {
                Ok(match (obj, field) {
                    (ToyObj::Root, "items") => {
                        let p = page(args, 2, 50)?;
                        Out::Connection(Connection::page((1..=5).map(ToyObj::Item).collect(), p))
                    }
                    (ToyObj::Root, "item") => match args["n"].as_i64() {
                        Some(0) => {
                            return Err(FieldError::new("no item 0").service("toy"));
                        }
                        n => Out::Object(ToyObj::Item(n.unwrap_or(1))),
                    },
                    (ToyObj::Item(n), "n") => Out::Value(json!(n)),
                    (ToyObj::Item(n), "next") => Out::Object(ToyObj::Item(n + 1)),
                    _ => Out::null(),
                })
            }
            .boxed()
        }
    }

    async fn run(q: &str) -> Value {
        run_vars(q, None).await
    }

    async fn run_vars(q: &str, vars: Option<Value>) -> Value {
        let req = Request {
            query: Some(q.into()),
            variables: vars,
            operation_name: None,
        };
        execute(&toy_schema(), &Toy, ToyObj::Root, req).await
    }

    #[tokio::test]
    async fn connection_paging_and_cursors() {
        let v = run("{ items(where:{}, first:2) { totalCount edges { cursor node { n } } pageInfo { hasNextPage endCursor } } }").await;
        assert_eq!(v["data"]["items"]["totalCount"], 5);
        assert_eq!(v["data"]["items"]["edges"][1]["node"]["n"], 2);
        assert_eq!(v["data"]["items"]["pageInfo"]["hasNextPage"], true);
        let end = v["data"]["items"]["pageInfo"]["endCursor"]
            .as_str()
            .unwrap()
            .to_string();
        let q = format!("{{ items(where:{{}}, first:5, after:\"{end}\") {{ edges {{ node {{ n }} }} pageInfo {{ hasNextPage hasPreviousPage }} }} }}");
        let v = run(&q).await;
        assert_eq!(v["data"]["items"]["edges"][0]["node"]["n"], 3);
        assert_eq!(v["data"]["items"]["edges"].as_array().unwrap().len(), 3);
        assert_eq!(v["data"]["items"]["pageInfo"]["hasNextPage"], false);
        assert_eq!(v["data"]["items"]["pageInfo"]["hasPreviousPage"], true);
    }

    #[tokio::test]
    async fn first_bounds_null_the_whole_response() {
        let v = run("{ items(where:{}, first:51) { totalCount } }").await;
        assert_eq!(v["data"], Value::Null);
        assert_eq!(v["errors"][0]["message"], "first: must be 50 or less");
        let v = run("{ items(where:{}, first:0) { totalCount } }").await;
        assert_eq!(v["errors"][0]["message"], "first: must be 1 or greater");
    }

    #[tokio::test]
    async fn validation_errors() {
        let v = run("{ items(first:2) { totalCount } }").await;
        assert_eq!(v["data"], Value::Null);
        assert_eq!(
            v["errors"][0]["message"],
            "argument: where is required on field: items but missing"
        );
        let v = run("{ nope }").await;
        assert_eq!(
            v["errors"][0]["message"],
            "Cannot query field \"nope\" on type \"Query\"."
        );
        let v = run("{ item(n:1, x:2) { n } }").await;
        assert_eq!(
            v["errors"][0]["message"],
            "Unknown argument \"x\" on field \"Query.item\"."
        );
        let v = run("{ item(n:1) }").await;
        assert!(v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("must have a selection"));
        let v = run("{ item(n:1) { n { x } } }").await;
        assert!(v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("no subfields"));
        let v = run("{ item(n:1) { ...Missing } }").await;
        assert_eq!(v["errors"][0]["message"], "Unknown fragment \"Missing\".");
        let v = run("{ item(n:1 ").await;
        assert!(v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("Syntax Error"));
    }

    #[tokio::test]
    async fn fragment_cycles_and_runaway_expansion_are_refused() {
        let v = run("{ item(n:1) { ...A } } fragment A on Item { n ...A }").await;
        assert_eq!(v["data"], Value::Null);
        assert_eq!(
            v["errors"][0]["message"],
            "Cannot spread fragment \"A\" within itself."
        );
        let v = run(
            "{ item(n:1) { ...A } } fragment A on Item { next { ...B } } fragment B on Item { next { ...A } }",
        )
        .await;
        assert_eq!(v["data"], Value::Null);
        assert!(v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("within itself"));
        // A chain of fragments nests deeper than any one of them.
        let mut q = String::from("{ item(n:1) { ...F0 } }");
        for i in 0..100 {
            q.push_str(&format!(
                " fragment F{i} on Item {{ next {{ ...F{} }} }}",
                i + 1
            ));
        }
        q.push_str(" fragment F100 on Item { n }");
        let v = run(&q).await;
        assert!(v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("too deep"));
        // Each fragment spreads the next one twice: 2^30 fields.
        let mut q = String::from("{ item(n:1) { ...G0 } }");
        for i in 0..30 {
            q.push_str(&format!(
                " fragment G{i} on Item {{ a: next {{ ...G{j} }} b: next {{ ...G{j} }} }}",
                j = i + 1
            ));
        }
        q.push_str(" fragment G30 on Item { n }");
        let v = run(&q).await;
        assert!(v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("too complex"));
    }

    #[tokio::test]
    async fn field_errors_null_the_field_with_path_and_extensions() {
        let v = run("{ ok: item(n:1) { n } bad: item(n:0) { n } }").await;
        assert_eq!(v["data"]["ok"]["n"], 1);
        assert_eq!(v["data"]["bad"], Value::Null);
        assert_eq!(v["errors"].as_array().unwrap().len(), 1);
        assert_eq!(v["errors"][0]["path"], json!(["bad"]));
        assert_eq!(v["errors"][0]["extensions"]["serviceName"], "toy");
    }

    #[tokio::test]
    async fn variables_fragments_typename_and_introspection() {
        let v = run_vars(
            "query Q($n: Int!) { item(n: $n) { __typename ...F next @skip(if: true) { n } } } fragment F on Item { n next { n } }",
            Some(json!({"n": 7})),
        )
        .await;
        assert_eq!(
            v["data"]["item"],
            json!({"__typename": "Item", "n": 7, "next": {"n": 8}})
        );
        let v = run("{ __schema { queryType { name } types { name kind } } __typename }").await;
        assert_eq!(v["data"]["__schema"]["queryType"]["name"], "Query");
        assert_eq!(v["data"]["__typename"], "Query");
        assert!(v["data"]["__schema"]["types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "ItemConnection" && t["kind"] == "OBJECT"));
        let v = run("{ __schema { queryType { fields { name } } } }").await;
        assert!(v["data"]["__schema"]["queryType"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "item"));
        let v = run("{ __type(name:\"Item\") { fields { name type { kind ofType { name } } } } }")
            .await;
        assert_eq!(v["data"]["__type"]["fields"][0]["name"], "n");
        assert_eq!(v["data"]["__type"]["fields"][0]["type"]["kind"], "NON_NULL");
        assert_eq!(
            v["data"]["__type"]["fields"][0]["type"]["ofType"]["name"],
            "Int"
        );
    }

    #[test]
    fn helpers() {
        assert_eq!(named("[Tag!]!"), "Tag");
        assert_eq!(decode_cursor(&cursor(12)), Some(12));
        assert_eq!(decode_cursor("bogus"), None);
        let mut args = Map::new();
        args.insert("w".into(), json!({"name": "x", "bad": 1}));
        assert!(arg_object(&args, "w", "W", &["name"]).unwrap_err().fatal);
        assert!(arg_object(&args, "missing", "W", &["name"])
            .unwrap()
            .is_none());
        args.insert("t".into(), json!("npm"));
        assert_eq!(arg_strs(&args, "t"), Some(vec!["npm".to_string()]));
        let g = group_by(vec![1, 2, 3, 4], |n| n % 2);
        assert_eq!(g, vec![(1, vec![1, 3]), (0, vec![2, 4])]);
    }
}
