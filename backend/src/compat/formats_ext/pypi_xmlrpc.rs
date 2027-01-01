//! Legacy PyPI XML-RPC on the simple endpoint (compat/PLAN-core.md 6.3;
//! REQ-AF-STORAGE-031): `pip search` and other legacy clients `POST` a
//! `text/xml` `<methodCall>` to `api/pypi/<key>/simple`, where Artifactory
//! answers it. The native handler serves XML-RPC (`browse`,
//! `list_packages`, `search`) at `/pypi/<key>/pypi`; `content::dispatch`
//! forwards such a call there instead of treating it as an upload.
//!
//! The `search` method itself lives here too; the native handler's XML-RPC
//! dispatch calls [`search`], so `pypi.rs` carries only the parser's
//! `<struct>` support (wave-core review minor).

use arsenal_store::StorePool;
use axum::http::{header, HeaderMap, Method};
use axum::response::Response;

use crate::api::handlers::error_helpers::map_db_err;
use crate::api::handlers::pypi::{normalize_pep503, XmlRpcFault, XmlRpcValue};

/// Whether a request to `api/pypi/<key>/<rest>` is an XML-RPC call on the
/// simple endpoint: a `POST` to `simple` (or `simple/`) with an XML body.
/// A twine upload is `multipart/form-data` and never matches.
pub fn is_call(method: &Method, headers: &HeaderMap, rest: &str) -> bool {
    *method == Method::POST
        && rest.trim_end_matches('/') == "simple"
        && headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .is_some_and(|ct| ct == "text/xml" || ct == "application/xml")
}

/// Fields `search` can match on, as PyPI's legacy XML-RPC named them.
const PYPI_SEARCH_FIELDS: [&str; 3] = ["name", "version", "summary"];
/// Most stored releases one `search` call scans (review minor: the scan was
/// unbounded); a repository past this answers from its first releases by
/// name.
const PYPI_SEARCH_MAX_ROWS: i64 = 50_000;
/// Most rows one `search` answer carries.
const PYPI_SEARCH_MAX_HITS: usize = 1_000;
/// Most terms one `search` call may carry over all fields.
const PYPI_SEARCH_MAX_TERMS: usize = 64;

/// A parsed `search(spec[, operator])` call: per field, the terms any one of
/// which must occur (case-insensitively) in that field; `all` when every
/// field must match (`"and"`, the default), else any one field.
#[derive(Debug, Clone, PartialEq)]
struct SearchSpec {
    fields: Vec<(&'static str, Vec<String>)>,
    all: bool,
}

impl SearchSpec {
    /// Whether one release matches. A spec without any terms matches
    /// nothing, as on PyPI.
    fn matches(&self, name: &str, version: &str, summary: &str) -> bool {
        if self.fields.is_empty() {
            return false;
        }
        let hit = |(field, terms): &(&'static str, Vec<String>)| {
            let text = match *field {
                "name" => name,
                "version" => version,
                _ => summary,
            }
            .to_lowercase();
            terms.iter().any(|t| text.contains(&t.to_lowercase()))
        };
        if self.all {
            self.fields.iter().all(hit)
        } else {
            self.fields.iter().any(hit)
        }
    }
}

/// The `search` parameters: a struct mapping field names to a string or a
/// list of strings, then an optional `"and"` / `"or"`. Unknown fields are
/// ignored, as PyPI ignored them.
fn search_spec_param(params: &[XmlRpcValue]) -> Result<SearchSpec, XmlRpcFault> {
    let usage = || {
        XmlRpcFault::invalid_params(
            "search() takes a struct of field terms and an optional 'and' / 'or'",
        )
    };
    let (members, all) = match params {
        [XmlRpcValue::Struct(m)] => (m, true),
        [XmlRpcValue::Struct(m), XmlRpcValue::Str(op)] => match op.trim() {
            "and" => (m, true),
            "or" => (m, false),
            _ => return Err(usage()),
        },
        _ => return Err(usage()),
    };
    let mut fields: Vec<(&'static str, Vec<String>)> = Vec::new();
    let mut total = 0;
    for (name, value) in members {
        let Some(field) = PYPI_SEARCH_FIELDS.iter().find(|f| **f == name.as_str()) else {
            continue;
        };
        let items: Vec<&XmlRpcValue> = match value {
            XmlRpcValue::Array(items) => items.iter().collect(),
            other => vec![other],
        };
        let mut terms = Vec::with_capacity(items.len());
        for item in items {
            match item {
                XmlRpcValue::Str(s) if !s.chars().any(char::is_control) => {
                    if !s.trim().is_empty() {
                        terms.push(s.trim().to_string());
                    }
                }
                _ => return Err(usage()),
            }
        }
        total += terms.len();
        if total > PYPI_SEARCH_MAX_TERMS {
            return Err(XmlRpcFault::invalid_params(format!(
                "search() accepts at most {PYPI_SEARCH_MAX_TERMS} terms"
            )));
        }
        if !terms.is_empty() {
            fields.push((field, terms));
        }
    }
    Ok(SearchSpec { fields, all })
}

/// One `search` result row.
#[derive(Debug, Clone, PartialEq)]
struct SearchHit {
    name: String,
    version: String,
    summary: String,
}

impl SearchHit {
    fn into_value(self) -> XmlRpcValue {
        XmlRpcValue::Struct(vec![
            ("name".to_string(), XmlRpcValue::Str(self.name)),
            ("version".to_string(), XmlRpcValue::Str(self.version)),
            ("summary".to_string(), XmlRpcValue::Str(self.summary)),
            ("_pypi_ordering".to_string(), XmlRpcValue::Int(0)),
        ])
    }
}

/// Fold stored `(name, version, summary)` rows into the `search` answer:
/// the matching releases, one per PEP 503 name and version, sorted by name.
fn search_hits(
    rows: Vec<(String, Option<String>, Option<String>)>,
    spec: &SearchSpec,
) -> Vec<SearchHit> {
    let mut out: std::collections::BTreeMap<(String, String), String> =
        std::collections::BTreeMap::new();
    for (name, version, summary) in rows {
        let Some(version) = version else { continue };
        let name = normalize_pep503(&name);
        let summary = summary.unwrap_or_default();
        if spec.matches(&name, &version, &summary) {
            out.entry((name, version)).or_insert(summary);
        }
    }
    out.into_iter()
        .take(PYPI_SEARCH_MAX_HITS)
        .map(|((name, version), summary)| SearchHit {
            name,
            version,
            summary,
        })
        .collect()
}

/// `search`: the releases in `repo_ids` matching `spec` (legacy PyPI
/// XML-RPC, which Artifactory answers on the simple endpoint).
async fn pypi_search(
    db: &StorePool,
    repo_ids: &[uuid::Uuid],
    spec: &SearchSpec,
) -> Result<Vec<SearchHit>, Response> {
    if spec.fields.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, Option<String>, Option<String>)> = arsenal_store::query_as(
        "SELECT a.name, a.version, MAX(am.metadata -> 'pkg_info' ->> 'summary') \
         FROM artifacts a \
         LEFT JOIN artifact_metadata am ON am.artifact_id = a.id \
         WHERE a.repository_id = ANY($1) AND a.is_deleted = false \
         GROUP BY a.name, a.version \
         ORDER BY a.name, a.version \
         LIMIT $2",
    )
    .bind(repo_ids)
    .bind(PYPI_SEARCH_MAX_ROWS)
    .fetch_all(db)
    .await
    .map_err(map_db_err)?;
    Ok(search_hits(rows, spec))
}

/// The native XML-RPC dispatch's `search` arm: parse the parameters and
/// answer from the releases in `repo_ids`, or the fault.
pub(crate) async fn search(
    db: &StorePool,
    repo_ids: &[uuid::Uuid],
    params: &[XmlRpcValue],
) -> Result<Result<XmlRpcValue, XmlRpcFault>, Response> {
    let spec = match search_spec_param(params) {
        Ok(spec) => spec,
        Err(fault) => return Ok(Err(fault)),
    };
    Ok(Ok(XmlRpcValue::Array(
        pypi_search(db, repo_ids, &spec)
            .await?
            .into_iter()
            .map(SearchHit::into_value)
            .collect(),
    )))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::handlers::pypi::{parse_xmlrpc_call, xmlrpc_value_xml};
    use axum::http::HeaderValue;

    fn headers(ct: Option<&'static str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(ct) = ct {
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
        }
        h
    }

    #[test]
    fn only_an_xml_post_to_simple_is_a_call() {
        let xml = headers(Some("text/xml"));
        assert!(is_call(&Method::POST, &xml, "simple"));
        assert!(is_call(&Method::POST, &xml, "simple/"));
        assert!(is_call(
            &Method::POST,
            &headers(Some("Application/XML; charset=utf-8")),
            "simple"
        ));
        assert!(!is_call(&Method::GET, &xml, "simple"));
        assert!(!is_call(&Method::POST, &xml, "simple/requests"));
        assert!(!is_call(&Method::POST, &xml, ""));
        assert!(!is_call(
            &Method::POST,
            &headers(Some("multipart/form-data; boundary=x")),
            "simple"
        ));
        assert!(!is_call(&Method::POST, &headers(None), "simple"));
    }

    /// The legacy `search` call (Artifactory answers it on the simple
    /// endpoint): a struct of field terms and an operator.
    #[test]
    fn xmlrpc_parses_a_search_struct() {
        let call = parse_xmlrpc_call(
            b"<?xml version=\"1.0\"?><methodCall><methodName>search</methodName><params>\
              <param><value><struct><member><name>name</name><value><array><data>\
              <value><string>req</string></value></data></array></value></member>\
              <member><name>summary</name><value>http</value></member></struct></value></param>\
              <param><value><string>or</string></value></param></params></methodCall>",
        )
        .expect("search call");
        assert_eq!(call.method, "search");
        let spec = search_spec_param(&call.params).expect("spec");
        assert!(!spec.all);
        assert_eq!(
            spec.fields,
            vec![
                ("name", vec!["req".to_string()]),
                ("summary", vec!["http".to_string()])
            ]
        );
        let empty =
            parse_xmlrpc_call(b"<methodCall><methodName>search</methodName><params><param><value><struct/></value></param></params></methodCall>")
                .expect("empty struct");
        assert_eq!(empty.params, vec![XmlRpcValue::Struct(vec![])]);
        assert!(parse_xmlrpc_call(
            b"<methodCall><methodName>search</methodName><params><param><value><struct><name>x</name></struct></value></param></params></methodCall>"
        )
        .is_err());
    }

    #[test]
    fn search_spec_rejects_bad_parameters_and_ignores_unknown_fields() {
        let s = |v: &str| XmlRpcValue::Str(v.to_string());
        let st = |m: Vec<(&str, XmlRpcValue)>| {
            XmlRpcValue::Struct(m.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
        };
        assert_eq!(search_spec_param(&[]).unwrap_err().code, -32602);
        assert_eq!(search_spec_param(&[s("x")]).unwrap_err().code, -32602);
        assert_eq!(
            search_spec_param(&[st(vec![]), s("xor")]).unwrap_err().code,
            -32602
        );
        assert_eq!(
            search_spec_param(&[st(vec![("name", XmlRpcValue::Int(1))])])
                .unwrap_err()
                .code,
            -32602
        );
        let spec = search_spec_param(&[st(vec![("author", s("bob")), ("name", s(" "))])])
            .expect("ignored");
        assert!(spec.all && spec.fields.is_empty());
        let many = XmlRpcValue::Array(
            (0..=PYPI_SEARCH_MAX_TERMS)
                .map(|i| s(&format!("t{i}")))
                .collect(),
        );
        assert!(search_spec_param(&[st(vec![("name", many)])]).is_err());
    }

    #[test]
    fn search_hits_match_case_insensitively_per_operator() {
        let and = SearchSpec {
            fields: vec![
                ("name", vec!["REQ".into()]),
                ("summary", vec!["http".into()]),
            ],
            all: true,
        };
        let or = SearchSpec {
            all: false,
            ..and.clone()
        };
        let rows = || {
            vec![
                (
                    "Requests".to_string(),
                    Some("2.0".to_string()),
                    Some("HTTP for humans".to_string()),
                ),
                ("requests".to_string(), Some("2.0".to_string()), None),
                (
                    "requests_toolbelt".to_string(),
                    Some("1.0".to_string()),
                    Some("utils".to_string()),
                ),
                (
                    "httpx".to_string(),
                    Some("0.1".to_string()),
                    Some("an http client".to_string()),
                ),
                ("nover".to_string(), None, Some("http".to_string())),
                ("other".to_string(), Some("1".to_string()), None),
            ]
        };
        let names = |hits: Vec<SearchHit>| -> Vec<(String, String)> {
            hits.into_iter().map(|h| (h.name, h.version)).collect()
        };
        assert_eq!(
            names(search_hits(rows(), &and)),
            vec![("requests".into(), "2.0".into())]
        );
        assert_eq!(
            names(search_hits(rows(), &or)),
            vec![
                ("httpx".into(), "0.1".into()),
                ("requests".into(), "2.0".into()),
                ("requests-toolbelt".into(), "1.0".into()),
            ]
        );
        let none = SearchSpec {
            fields: vec![],
            all: false,
        };
        assert!(search_hits(rows(), &none).is_empty());
        let value = search_hits(rows(), &and).remove(0).into_value();
        let mut xml = String::new();
        xmlrpc_value_xml(&value, &mut xml);
        assert_eq!(
            xml,
            "<value><struct><member><name>name</name><value><string>requests</string></value></member>\
             <member><name>version</name><value><string>2.0</string></value></member>\
             <member><name>summary</name><value><string>HTTP for humans</string></value></member>\
             <member><name>_pypi_ordering</name><value><int>0</int></value></member></struct></value>"
        );
    }

    #[test]
    fn search_answers_are_capped() {
        let spec = SearchSpec {
            fields: vec![("name", vec!["p".into()])],
            all: true,
        };
        let rows = (0..PYPI_SEARCH_MAX_HITS + 5)
            .map(|i| (format!("p{i:05}"), Some("1".to_string()), None))
            .collect();
        assert_eq!(search_hits(rows, &spec).len(), PYPI_SEARCH_MAX_HITS);
    }
}
