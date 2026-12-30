//! The deprecated metadata GraphQL endpoint (`POST /metadata/api/v1/query`,
//! REQ-INTEGRATIONS-028).
//!
//! Root `packages(filter: PackageFilter!, first, after)` answers a
//! connection of `{name packageType ...}` over the same readable
//! `packages` rows as OneModel's `storedPackages`
//! ([`super::stored_packages::Store`]). The server is graphql-js shaped:
//! validation errors use its wording and answer `400`; `GET` answers `405`
//! (only `POST` is routed).

use std::sync::{Arc, LazyLock};

use futures::future::BoxFuture;
use futures::FutureExt;
use serde_json::{json, Map, Value};

use super::exec::{
    a, arg_object, arg_strs, f, page, ArgDef, Connection, FieldError, MessageStyle, Out, Resolver,
    Schema, PAGING,
};
use super::stored_packages::{formats_of, NameFilter, Pkg, Store};

/// Page size when `first` is absent, and the largest one allowed.
const DEFAULT_PAGE: usize = 25;
const MAX_PAGE: i64 = 1000;

/// Input type of `packages(filter:)`.
pub const FILTER_TYPE: &str = "PackageFilter";
/// Allowed keys of [`FILTER_TYPE`].
pub const FILTER_KEYS: [&str; 3] = ["name", "packageTypeIn", "nameContains"];

const PACKAGES_ARGS: [ArgDef; 3] = [a("filter", "PackageFilter!"), PAGING[0], PAGING[1]];

/// The metadata schema.
pub static METADATA: LazyLock<Schema> = LazyLock::new(|| {
    let mut s = Schema::new("Query");
    s.style = MessageStyle::GraphqlJs;
    s.add(
        "Query",
        &[f("packages", "PackageConnection!", &PACKAGES_ARGS)],
    );
    s.add(
        "Package",
        &[
            f("name", "String!", &[]),
            f("packageType", "String!", &[]),
            f("description", "String", &[]),
            f("created", "Date", &[]),
            f("modified", "Date", &[]),
        ],
    );
    s.add_connection("PackageConnection", "[PackageEdge!]!", "Package!");
    s
});

/// The package filter of `packages(filter:)`: `name` is exact unless it
/// holds a `*` wildcard, `nameContains` a substring, `packageTypeIn` the
/// OneModel type names.
pub fn filter_of(args: &Map<String, Value>) -> Result<NameFilter, FieldError> {
    let Some(w) = arg_object(args, "filter", FILTER_TYPE, &FILTER_KEYS)? else {
        return Ok(NameFilter::default());
    };
    let name = w.get("name").and_then(Value::as_str);
    let mut filter = NameFilter {
        contains: w
            .get("nameContains")
            .and_then(Value::as_str)
            .map(str::to_string),
        formats: arg_strs(w, "packageTypeIn").map(|t| formats_of(&t)),
        ..Default::default()
    };
    match name {
        Some(n) if n.contains('*') => {
            // The store narrows by the literal prefix; the glob is applied
            // by [`admits`] afterwards.
            let prefix = n.split('*').next().unwrap_or_default();
            filter.prefix = (!prefix.is_empty()).then(|| prefix.to_string());
        }
        Some(n) => filter.name = Some(n.to_string()),
        None => {}
    }
    Ok(filter)
}

/// Whether `name` matches a `*` glob `pattern` (`*` is any run of
/// characters, everything else literal).
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name.ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

/// Whether a package found by [`filter_of`] passes the `name` glob.
fn admits(args: &Map<String, Value>, pkg: &Pkg) -> bool {
    args.get("filter")
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
        .is_none_or(|p| !p.contains('*') || glob_match(p, &pkg.name))
}

/// The objects of the metadata schema.
pub enum Obj {
    Query,
    Package(Arc<Pkg>),
}

/// The metadata resolver for one caller.
pub struct Metadata {
    pub store: Store,
}

fn date(d: Option<chrono::DateTime<chrono::Utc>>) -> Value {
    d.map_or(Value::Null, |d| {
        Value::String(d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    })
}

fn package(pkg: &Pkg, field: &str) -> Out<Obj> {
    Out::Value(match field {
        "name" => json!(pkg.name),
        "packageType" => json!(pkg.ty),
        "description" => json!(pkg.description()),
        "created" => date(pkg.created()),
        "modified" => date(pkg.modified()),
        _ => Value::Null,
    })
}

impl Resolver for Metadata {
    type Obj = Obj;

    fn type_name(&self, obj: &Obj) -> &'static str {
        match obj {
            Obj::Query => "Query",
            Obj::Package(_) => "Package",
        }
    }

    fn resolve<'a>(
        &'a self,
        obj: &'a Obj,
        field: &'a str,
        args: &'a Map<String, Value>,
    ) -> BoxFuture<'a, Result<Out<Obj>, FieldError>> {
        async move {
            match obj {
                Obj::Query if field == "packages" => {
                    let filter = filter_of(args)?;
                    let p = page(args, DEFAULT_PAGE, MAX_PAGE)?;
                    let all = self
                        .store
                        .packages(&filter)
                        .await?
                        .into_iter()
                        .filter(|pkg| admits(args, pkg))
                        .map(Obj::Package)
                        .collect();
                    Ok(Out::Connection(Connection::page(all, p)))
                }
                Obj::Query => Ok(Out::null()),
                Obj::Package(p) => Ok(package(p, field)),
            }
        }
        .boxed()
    }
}

/// The HTTP status of a metadata response: a request that never reached
/// execution (`data` absent or `null` with errors) answers `400`, as
/// graphql-js servers do.
pub fn status_of(body: &Value) -> axum::http::StatusCode {
    let failed = body.get("data").is_none_or(Value::is_null)
        && body
            .get("errors")
            .and_then(Value::as_array)
            .is_some_and(|e| !e.is_empty());
    if failed {
        axum::http::StatusCode::BAD_REQUEST
    } else {
        axum::http::StatusCode::OK
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::graphql::exec::{execute, Request};

    struct Empty;

    impl Resolver for Empty {
        type Obj = ();
        fn type_name(&self, _: &()) -> &'static str {
            "Query"
        }
        fn resolve<'a>(
            &'a self,
            _: &'a (),
            _: &'a str,
            _: &'a Map<String, Value>,
        ) -> BoxFuture<'a, Result<Out<()>, FieldError>> {
            async {
                Ok(Out::Connection(Connection::page(
                    Vec::new(),
                    page(&Map::new(), 1, 1)?,
                )))
            }
            .boxed()
        }
    }

    fn req(q: &str) -> Request {
        Request {
            query: Some(q.into()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn missing_filter_is_a_graphql_js_validation_error() {
        let out = execute(
            &METADATA,
            &Empty,
            (),
            req("{ packages(first:1) { edges { node { name } } } }"),
        )
        .await;
        assert!(out["data"].is_null());
        assert_eq!(
            out["errors"][0]["message"],
            "Field \"packages\" argument \"filter\" of type \"PackageFilter!\" is required, but it was not provided."
        );
        assert_eq!(status_of(&out), axum::http::StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_valid_query_answers_200_with_a_connection() {
        let out = execute(
            &METADATA,
            &Empty,
            (),
            req(r#"{ packages(filter:{name:"x"}, first: 5) { edges { node { name packageType } } pageInfo { hasNextPage endCursor } } }"#),
        )
        .await;
        assert_eq!(out["data"]["packages"]["edges"], json!([]));
        assert_eq!(out["data"]["packages"]["pageInfo"]["hasNextPage"], false);
        assert_eq!(status_of(&out), axum::http::StatusCode::OK);
    }

    #[test]
    fn filter_mapping() {
        let args = |v: Value| v.as_object().unwrap().clone();
        let f = filter_of(&args(json!({"filter": {"name": "p"}}))).unwrap();
        assert_eq!(f.name.as_deref(), Some("p"));
        let f = filter_of(&args(json!({"filter": {"name": "ab*z"}}))).unwrap();
        assert_eq!((f.name, f.prefix.as_deref()), (None, Some("ab")));
        let f = filter_of(&args(json!({"filter": {"packageTypeIn": ["npm"]}}))).unwrap();
        assert_eq!(f.formats, Some(vec!["npm".to_string()]));
        let e = filter_of(&args(json!({"filter": {"bogus": 1}}))).unwrap_err();
        assert!(e.fatal);
        assert!(e.message.contains("PackageFilter"));
    }

    #[test]
    fn globs() {
        assert!(glob_match("a*", "abc"));
        assert!(glob_match("*c", "abc"));
        assert!(glob_match("a*b*c", "a-b-c"));
        assert!(glob_match("*", ""));
        assert!(!glob_match("a*b*c", "a-c-b"));
        assert!(!glob_match("ab*ba", "aba"));
        assert!(glob_match("abc", "abc"));
        assert!(!glob_match("abc", "abd"));
    }

    #[test]
    fn package_fields() {
        let pkg = Pkg {
            name: "p".into(),
            ty: "npm",
            rows: Vec::new(),
        };
        assert!(matches!(package(&pkg, "packageType"), Out::Value(v) if v == "npm"));
        assert!(matches!(package(&pkg, "created"), Out::Value(Value::Null)));
        assert!(matches!(package(&pkg, "other"), Out::Value(Value::Null)));
    }
}
