//! The OneModel schema this server answers (plan task 8.2): the query root
//! with the Platform Federation `grid` namespace (REQ-FEDERATION-018, 019).
//!
//! Only `GridQueries`, `GridMonitoringEntityWhereInput` and
//! `GridMonitoringListStatus` are pinned by observation; the result types
//! behind them are a minimal shape of our own, since every grid resolver
//! answers `404: Not Found` on a deployment without Platform Federation.
//!
//! The model is a static table; [`type_doc`] / [`schema_doc`] render it as
//! introspection JSON and [`sdl`] as the supergraph SDL.

use serde_json::{json, Value};

/// The kind of a named type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Scalar,
    Object,
    InputObject,
    Enum,
}

impl Kind {
    fn introspection(self) -> &'static str {
        match self {
            Kind::Scalar => "SCALAR",
            Kind::Object => "OBJECT",
            Kind::InputObject => "INPUT_OBJECT",
            Kind::Enum => "ENUM",
        }
    }
}

/// A field (object types) or input field (input objects); `ty` is an SDL
/// type reference such as `[Edge!]!`.
#[derive(Debug, Clone, Copy)]
pub struct FieldDef {
    pub name: &'static str,
    pub ty: &'static str,
    pub args: &'static [(&'static str, &'static str)],
}

/// A named type.
#[derive(Debug, Clone, Copy)]
pub struct TypeDef {
    pub name: &'static str,
    pub kind: Kind,
    pub fields: &'static [FieldDef],
    pub enum_values: &'static [&'static str],
}

const fn f(name: &'static str, ty: &'static str) -> FieldDef {
    FieldDef {
        name,
        ty,
        args: &[],
    }
}

const fn scalar(name: &'static str) -> TypeDef {
    TypeDef {
        name,
        kind: Kind::Scalar,
        fields: &[],
        enum_values: &[],
    }
}

const fn object(name: &'static str, fields: &'static [FieldDef]) -> TypeDef {
    TypeDef {
        name,
        kind: Kind::Object,
        fields,
        enum_values: &[],
    }
}

const fn input(name: &'static str, fields: &'static [FieldDef]) -> TypeDef {
    TypeDef {
        name,
        kind: Kind::InputObject,
        fields,
        enum_values: &[],
    }
}

const fn enumeration(name: &'static str, values: &'static [&'static str]) -> TypeDef {
    TypeDef {
        name,
        kind: Kind::Enum,
        fields: &[],
        enum_values: values,
    }
}

/// The query root's name.
pub const QUERY: &str = "Query";

/// Every type of the schema, in SDL order.
pub const TYPES: &[TypeDef] = &[
    object(QUERY, &[f("grid", "GridQueries!")]),
    object(
        "GridQueries",
        &[
            FieldDef {
                name: "getTopology",
                ty: "GridTopology!",
                args: &[("key", "ID!")],
            },
            FieldDef {
                name: "searchMonitoringEntitySummaries",
                ty: "[GridMonitoringEntitySummary!]!",
                args: &[("where", "GridMonitoringEntitySummaryWhereInput!")],
            },
            FieldDef {
                name: "searchMonitoringEntities",
                ty: "GridMonitoringEntityConnection!",
                args: &[
                    ("where", "GridMonitoringEntityWhereInput!"),
                    ("first", "Int"),
                    ("after", "String"),
                ],
            },
            FieldDef {
                name: "getMonitoringEntity",
                ty: "GridMonitoringEntity!",
                args: &[("where", "GridMonitoringEntityGetInput!")],
            },
        ],
    ),
    object("GridTopology", &[f("key", "ID!"), f("name", "String")]),
    input(
        "GridMonitoringEntitySummaryWhereInput",
        &[f("topologyKey", "ID!")],
    ),
    object(
        "GridMonitoringEntitySummary",
        &[
            f("entityType", "GridEntityTypeKey!"),
            f("totalCount", "Int!"),
            f("failedCount", "Int!"),
            f("inProgressCount", "Int!"),
            f("syncedCount", "Int!"),
        ],
    ),
    input(
        "GridMonitoringEntityWhereInput",
        &[
            f("topologyKey", "ID!"),
            f("entityType", "GridEntityTypeKey"),
            f("status", "GridMonitoringListStatus!"),
        ],
    ),
    enumeration(
        "GridMonitoringListStatus",
        &["ALL", "FAILED", "IN_PROGRESS", "SYNCED"],
    ),
    input(
        "GridMonitoringEntityGetInput",
        &[
            f("topologyKey", "ID!"),
            f("entityType", "GridEntityTypeKey!"),
            f("entityId", "ID!"),
        ],
    ),
    object(
        "GridMonitoringEntityConnection",
        &[
            f("totalCount", "Int!"),
            f("edges", "[GridMonitoringEntityEdge!]!"),
            f("pageInfo", "PageInfo!"),
        ],
    ),
    object(
        "GridMonitoringEntityEdge",
        &[f("node", "GridMonitoringEntity!"), f("cursor", "String!")],
    ),
    object(
        "GridMonitoringEntity",
        &[
            f("entityId", "ID!"),
            f("entityType", "GridEntityTypeKey!"),
            f("status", "GridMonitoringStatus!"),
            f("lastUpdated", "String"),
        ],
    ),
    enumeration("GridMonitoringStatus", &["FAILED", "IN_PROGRESS", "SYNCED"]),
    object(
        "PageInfo",
        &[
            f("hasNextPage", "Boolean!"),
            f("hasPreviousPage", "Boolean!"),
            f("startCursor", "String"),
            f("endCursor", "String"),
        ],
    ),
    scalar("GridEntityTypeKey"),
    scalar("ID"),
    scalar("String"),
    scalar("Int"),
    scalar("Float"),
    scalar("Boolean"),
];

/// A named type by name.
pub fn lookup(name: &str) -> Option<&'static TypeDef> {
    TYPES.iter().find(|t| t.name == name)
}

/// A parsed SDL type reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeRef {
    Named(String),
    List(Box<TypeRef>),
    NonNull(Box<TypeRef>),
}

impl TypeRef {
    /// Parse `ty` (`Name`, `[T]`, `T!`).
    pub fn parse(ty: &str) -> TypeRef {
        if let Some(inner) = ty.strip_suffix('!') {
            TypeRef::NonNull(Box::new(TypeRef::parse(inner)))
        } else if let Some(inner) = ty.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            TypeRef::List(Box::new(TypeRef::parse(inner)))
        } else {
            TypeRef::Named(ty.to_string())
        }
    }

    /// The named type at the bottom.
    pub fn named(&self) -> &str {
        match self {
            TypeRef::Named(n) => n,
            TypeRef::List(t) | TypeRef::NonNull(t) => t.named(),
        }
    }

    fn introspection(&self) -> Value {
        match self {
            TypeRef::Named(n) => json!({
                "__typename": "__Type",
                "kind": lookup(n).map_or("SCALAR", |t| t.kind.introspection()),
                "name": n,
                "ofType": null,
            }),
            TypeRef::List(t) => json!({
                "__typename": "__Type", "kind": "LIST", "name": null, "ofType": t.introspection(),
            }),
            TypeRef::NonNull(t) => json!({
                "__typename": "__Type", "kind": "NON_NULL", "name": null, "ofType": t.introspection(),
            }),
        }
    }
}

fn input_value(name: &str, ty: &str) -> Value {
    json!({
        "__typename": "__InputValue",
        "name": name,
        "description": null,
        "type": TypeRef::parse(ty).introspection(),
        "defaultValue": null,
        "isDeprecated": false,
        "deprecationReason": null,
    })
}

fn render(t: &TypeDef) -> Value {
    let fields = (t.kind == Kind::Object).then(|| {
        t.fields
            .iter()
            .map(|fd| {
                json!({
                    "__typename": "__Field",
                    "name": fd.name,
                    "description": null,
                    "args": fd.args.iter().map(|(n, ty)| input_value(n, ty)).collect::<Vec<_>>(),
                    "type": TypeRef::parse(fd.ty).introspection(),
                    "isDeprecated": false,
                    "deprecationReason": null,
                })
            })
            .collect::<Vec<_>>()
    });
    let input_fields = (t.kind == Kind::InputObject).then(|| {
        t.fields
            .iter()
            .map(|fd| input_value(fd.name, fd.ty))
            .collect::<Vec<_>>()
    });
    let enum_values = (t.kind == Kind::Enum).then(|| {
        t.enum_values
            .iter()
            .map(|v| {
                json!({
                    "__typename": "__EnumValue",
                    "name": v,
                    "description": null,
                    "isDeprecated": false,
                    "deprecationReason": null,
                })
            })
            .collect::<Vec<_>>()
    });
    json!({
        "__typename": "__Type",
        "kind": t.kind.introspection(),
        "name": t.name,
        "description": null,
        "specifiedByURL": null,
        "fields": fields,
        "inputFields": input_fields,
        "interfaces": (t.kind == Kind::Object).then(Vec::<Value>::new),
        "enumValues": enum_values,
        "possibleTypes": null,
        "ofType": null,
    })
}

/// The introspection document of a named type (`__type(name:)`).
pub fn type_doc(name: &str) -> Option<Value> {
    lookup(name).map(render)
}

/// The introspection document of the schema (`__schema`).
pub fn schema_doc() -> Value {
    json!({
        "__typename": "__Schema",
        "description": null,
        "queryType": type_doc(QUERY),
        "mutationType": null,
        "subscriptionType": null,
        "types": TYPES.iter().map(render).collect::<Vec<_>>(),
        "directives": [],
    })
}

/// The supergraph schema as SDL.
pub fn sdl() -> String {
    let mut out = String::from("schema {\n  query: Query\n}\n");
    for t in TYPES {
        out.push('\n');
        match t.kind {
            Kind::Scalar => {
                if !matches!(t.name, "ID" | "String" | "Int" | "Float" | "Boolean") {
                    out.push_str(&format!("scalar {}\n", t.name));
                } else {
                    out.pop();
                }
            }
            Kind::Enum => {
                out.push_str(&format!("enum {} {{\n", t.name));
                for v in t.enum_values {
                    out.push_str(&format!("  {v}\n"));
                }
                out.push_str("}\n");
            }
            Kind::Object | Kind::InputObject => {
                let kw = if t.kind == Kind::Object {
                    "type"
                } else {
                    "input"
                };
                out.push_str(&format!("{kw} {} {{\n", t.name));
                for fd in t.fields {
                    let args = if fd.args.is_empty() {
                        String::new()
                    } else {
                        let list: Vec<String> =
                            fd.args.iter().map(|(n, ty)| format!("{n}: {ty}")).collect();
                        format!("({})", list.join(", "))
                    };
                    out.push_str(&format!("  {}{args}: {}\n", fd.name, fd.ty));
                }
                out.push_str("}\n");
            }
        }
    }
    out
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_referenced_type_is_defined() {
        for t in TYPES {
            for fd in t.fields {
                assert!(lookup(TypeRef::parse(fd.ty).named()).is_some(), "{}", fd.ty);
                for (_, ty) in fd.args {
                    let named = lookup(TypeRef::parse(ty).named()).unwrap();
                    assert!(
                        named.kind != Kind::Object,
                        "argument {ty} must be an input type"
                    );
                }
            }
            if t.kind == Kind::InputObject {
                for fd in t.fields {
                    assert_ne!(
                        lookup(TypeRef::parse(fd.ty).named()).unwrap().kind,
                        Kind::Object
                    );
                }
            }
        }
    }

    #[test]
    fn type_refs_round_trip() {
        assert_eq!(
            TypeRef::parse("[A!]!"),
            TypeRef::NonNull(Box::new(TypeRef::List(Box::new(TypeRef::NonNull(
                Box::new(TypeRef::Named("A".into()))
            )))))
        );
        assert_eq!(TypeRef::parse("[A!]!").named(), "A");
    }

    #[test]
    fn grid_queries_has_the_observed_fields_and_arguments() {
        let doc = type_doc("GridQueries").unwrap();
        let mut names: Vec<&str> = doc["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "getMonitoringEntity",
                "getTopology",
                "searchMonitoringEntities",
                "searchMonitoringEntitySummaries"
            ]
        );
        let search = doc["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "searchMonitoringEntities")
            .unwrap();
        let args: Vec<&str> = search["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect();
        assert_eq!(args, ["where", "first", "after"]);
        assert_eq!(search["args"][0]["type"]["kind"], "NON_NULL");
        assert_eq!(
            search["args"][0]["type"]["ofType"]["name"],
            "GridMonitoringEntityWhereInput"
        );
    }

    #[test]
    fn where_input_and_status_enum_match_the_observation() {
        let doc = type_doc("GridMonitoringEntityWhereInput").unwrap();
        let fields = doc["inputFields"].as_array().unwrap();
        let shape: Vec<(String, String)> = fields
            .iter()
            .map(|f| {
                let t = &f["type"];
                let name = t["name"].as_str().or(t["ofType"]["name"].as_str()).unwrap();
                (
                    f["name"].as_str().unwrap().to_string(),
                    format!("{}:{name}", t["kind"].as_str().unwrap()),
                )
            })
            .collect();
        assert_eq!(
            shape,
            [
                ("topologyKey".into(), "NON_NULL:ID".into()),
                ("entityType".into(), "SCALAR:GridEntityTypeKey".into()),
                ("status".into(), "NON_NULL:GridMonitoringListStatus".into()),
            ]
        );
        let e = type_doc("GridMonitoringListStatus").unwrap();
        assert_eq!(e["kind"], "ENUM");
        assert_eq!(e["enumValues"].as_array().unwrap().len(), 4);
        assert_eq!(e["fields"], Value::Null);
    }

    #[test]
    fn schema_lists_grid_on_the_query_root() {
        let doc = schema_doc();
        assert_eq!(doc["queryType"]["name"], QUERY);
        assert!(doc["queryType"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "grid"));
        assert_eq!(doc["types"].as_array().unwrap().len(), TYPES.len());
        assert!(type_doc("Nope").is_none());
    }

    #[test]
    fn sdl_has_the_schema_block_and_every_type() {
        let s = sdl();
        assert!(s.starts_with("schema {\n  query: Query\n}\n"));
        assert!(s.contains("type Query {\n  grid: GridQueries!\n}"));
        assert!(s.contains(
            "  searchMonitoringEntities(where: GridMonitoringEntityWhereInput!, first: Int, after: String): GridMonitoringEntityConnection!"
        ));
        assert!(s.contains("enum GridMonitoringListStatus {\n  ALL\n"));
        assert!(s.contains("input GridMonitoringEntityWhereInput {"));
        assert!(s.contains("scalar GridEntityTypeKey\n"));
        assert!(!s.contains("scalar String"));
        assert!(!s.contains("\n\n\n"));
    }
}
