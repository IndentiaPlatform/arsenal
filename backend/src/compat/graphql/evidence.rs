//! OneModel `evidence` namespace (REQ-INTEGRATIONS-031, REQ-JF-CLI-021).
//!
//! The fork stores no evidence (deploying it is an Enterprise+ feature on
//! the original, REQ-JF-CLI-022), so every search over a readable repository
//! answers the empty connection and every `getEvidence` "evidence not found".
//! What is modelled is the schema `jf evd get` queries and the observed
//! errors: an unknown (or unreadable) repository answers
//! `searchEvidence:null` with "Repository <key> not found" (`jfevd`).
//!
//! Paging: out-of-range `first` (0, 101) is accepted without error
//! (observed); no 1..100 rule is assumed (DEEP-INV-ANS-PLATFORM-061).

use serde_json::{Map, Value};

use super::exec::{a, arg_object, arg_str, f, ArgDef, Connection, FieldError, Page, Schema};

/// Service named in the `extensions` of an evidence error (observed).
pub const SERVICE: &str = "jfevd";

/// Allowed keys of `EvidenceWhereInput`.
pub const WHERE: [&str; 1] = ["hasSubjectWith"];
/// Allowed keys of `EvidenceSubjectWhereInput`.
pub const SUBJECT_WHERE: [&str; 4] = ["repositoryKey", "path", "name", "sha256"];

const SEARCH_ARGS: [ArgDef; 3] = [
    a("where", "EvidenceWhereInput!"),
    a("first", "Int"),
    a("after", "String"),
];
const GET_ARGS: [ArgDef; 4] = [
    a("repositoryKey", "String!"),
    a("path", "String!"),
    a("name", "String!"),
    a("includePredicate", "Boolean"),
];
/// Paging of a nested evidence connection (release bundle versions, builds).
pub const CONNECTION_ARGS: [ArgDef; 2] = [a("first", "Int"), a("after", "String")];

/// Add the evidence types to `s` (the `evidence` root field is added by the
/// caller).
pub fn add_types(s: &mut Schema) {
    s.add(
        "EvidenceQueries",
        &[
            f("searchEvidence", "EvidenceConnection", &SEARCH_ARGS),
            f("getEvidence", "Evidence", &GET_ARGS),
        ],
    );
    s.add(
        "Evidence",
        &[
            f("id", "String", &[]),
            f("name", "String!", &[]),
            f("path", "String!", &[]),
            f("repositoryKey", "String!", &[]),
            f("sha256", "String", &[]),
            f("downloadPath", "String", &[]),
            f("predicateCategory", "String", &[]),
            f("predicateType", "String", &[]),
            f("predicateSlug", "String", &[]),
            f("predicate", "JSON", &[]),
            f("verified", "Boolean", &[]),
            f("createdAt", "Date", &[]),
            f("createdBy", "String", &[]),
            f("providerId", "String", &[]),
            f("stageName", "String", &[]),
            f("signingKey", "EvidenceSigningKey", &[]),
            f("subject", "EvidenceSubject", &[]),
            f("attachments", "[EvidenceAttachment!]", &[]),
        ],
    );
    s.add(
        "EvidenceSigningKey",
        &[f("alias", "String", &[]), f("publicKey", "String", &[])],
    );
    s.add(
        "EvidenceSubject",
        &[
            f("repositoryKey", "String", &[]),
            f("path", "String", &[]),
            f("name", "String", &[]),
            f("sha256", "String", &[]),
            f("fullPath", "String", &[]),
        ],
    );
    s.add(
        "EvidenceAttachment",
        &[
            f("name", "String", &[]),
            f("sha256", "String", &[]),
            f("type", "String", &[]),
            f("downloadPath", "String", &[]),
        ],
    );
    s.add_connection("EvidenceConnection", "[EvidenceEdge!]!", "Evidence!");
}

/// The subject repository of a `searchEvidence(where:{hasSubjectWith:{...}})`;
/// unknown keys at either level are validation errors.
pub fn subject_repository(args: &Map<String, Value>) -> Result<Option<String>, FieldError> {
    let Some(w) = arg_object(args, "where", "EvidenceWhereInput", &WHERE)? else {
        return Err(FieldError::invalid(
            "argument: where is required on field: searchEvidence but missing",
        ));
    };
    let subject = arg_object(
        w,
        "hasSubjectWith",
        "EvidenceSubjectWhereInput",
        &SUBJECT_WHERE,
    )?;
    Ok(subject
        .and_then(|s| arg_str(s, "repositoryKey"))
        .map(str::to_string))
}

/// The page a `first`/`after` pair asks for. Any integer `first` is accepted
/// (observed: 0 and 101 answer without error); a negative one reads as 0
/// and an unreadable cursor as the start.
pub fn lenient_page(args: &Map<String, Value>) -> Page {
    let limit = match args.get("first").and_then(Value::as_i64) {
        Some(n) => n.max(0) as usize,
        None => usize::MAX,
    };
    let offset = arg_str(args, "after")
        .and_then(super::exec::decode_cursor)
        .map_or(0, |i| i + 1);
    Page { offset, limit }
}

/// The (always empty) evidence of a subject.
pub fn search<O>(args: &Map<String, Value>) -> Connection<O> {
    Connection::page(Vec::new(), lenient_page(args))
}

/// The error of `searchEvidence` for a repository that does not exist (or
/// that the caller cannot read).
pub fn missing_repository(key: &str) -> FieldError {
    FieldError::new(format!("Repository {key} not found")).service(SERVICE)
}

/// The error of `getEvidence` (no evidence is ever stored).
pub fn missing_evidence(args: &Map<String, Value>) -> FieldError {
    FieldError::new(format!(
        "evidence not found: {}",
        arg_str(args, "name").unwrap_or_default()
    ))
    .service(SERVICE)
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn subject_repository_reads_the_nested_key() {
        let a = args(
            json!({"where": {"hasSubjectWith": {"repositoryKey": "r", "path": "", "name": "e"}}}),
        );
        assert_eq!(subject_repository(&a).unwrap().as_deref(), Some("r"));
        let a = args(json!({"where": {"hasSubjectWith": {"sha256": "x"}}}));
        assert_eq!(subject_repository(&a).unwrap(), None);
    }

    #[test]
    fn subject_repository_rejects_unknown_keys_and_missing_where() {
        let e = subject_repository(&args(json!({"where": {"bogus": 1}}))).unwrap_err();
        assert!(e.fatal);
        assert_eq!(
            e.message,
            "Field \"bogus\" is not defined by type \"EvidenceWhereInput\"."
        );
        let e =
            subject_repository(&args(json!({"where": {"hasSubjectWith": {"x": 1}}}))).unwrap_err();
        assert!(e.message.contains("EvidenceSubjectWhereInput"));
        assert!(subject_repository(&args(json!({}))).unwrap_err().fatal);
    }

    #[test]
    fn out_of_range_first_is_accepted() {
        for first in [0, 101, -3] {
            let c: Connection<()> = search(&args(json!({ "first": first })));
            assert_eq!(c.total, 0);
            assert!(!c.has_next);
        }
        assert_eq!(lenient_page(&args(json!({}))).limit, usize::MAX);
        assert_eq!(
            lenient_page(&args(json!({"after": super::super::exec::cursor(4)}))).offset,
            5
        );
        assert_eq!(lenient_page(&args(json!({"after": "junk"}))).offset, 0);
    }

    #[test]
    fn errors_name_the_evidence_service() {
        let e = missing_repository("r-absent");
        assert_eq!(e.message, "Repository r-absent not found");
        assert_eq!(e.extensions, Some(json!({"serviceName": "jfevd"})));
        assert!(!e.fatal);
        let e = missing_evidence(&args(json!({"name": "n"})));
        assert_eq!(e.message, "evidence not found: n");
    }

    #[test]
    fn types_cover_the_jf_evd_get_selection() {
        let mut s = Schema::new("Query");
        add_types(&mut s);
        let ev = &s.types["Evidence"];
        for fd in [
            "predicateSlug",
            "predicateType",
            "downloadPath",
            "verified",
            "signingKey",
            "createdBy",
            "createdAt",
            "subject",
            "attachments",
        ] {
            assert!(ev.fields.iter().any(|f| f.name == fd), "{fd}");
        }
        assert!(s.types.contains_key("EvidenceEdge"));
    }
}
