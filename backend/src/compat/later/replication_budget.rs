//! Replication pattern budget (REQ-LATER-MISC-026).
//!
//! The original stores a replication's include/exclude path patterns with its
//! job details, which have a fixed size. A `PUT $AF/api/replications/<key>`
//! whose patterns and metadata do not fit answers `413` before any other
//! target check:
//! "Replication job details configuration exceeds the maximum allowed size.
//! Please reduce the number of include/exclude patterns. Available size for
//! patterns and metadata: ~1848 characters. actual size: <n> characters."
//!
//! Hooked into `compat/cleanup/replication.rs` `put_config` (hook H8).

use axum::http::StatusCode;
use serde_json::Value;

use crate::compat::error::ArtifactoryError;

/// Characters the job details leave for patterns and metadata.
pub const BUDGET: usize = 1848;

/// Body fields counted against the budget: the patterns plus the metadata
/// the job details carry alongside them.
const MEASURED: &[&str] = &[
    "includePathPrefixPattern",
    "excludePathPrefixPattern",
    "url",
    "cronExp",
    "pathPrefix",
];

/// Size of the patterns and metadata of a replication body, in characters.
pub fn measure(body: &Value, repo_key: &str) -> usize {
    let fields: usize = MEASURED
        .iter()
        .filter_map(|f| body.get(*f).and_then(Value::as_str))
        .map(|s| s.chars().count())
        .sum();
    fields + repo_key.chars().count()
}

/// The `413` refusal text for an `actual` size.
pub fn message(actual: usize) -> String {
    format!(
        "Replication job details configuration exceeds the maximum allowed size. Please reduce \
         the number of include/exclude patterns. Available size for patterns and metadata: \
         ~{BUDGET} characters. actual size: {actual} characters."
    )
}

/// `Err(413)` when the body's patterns and metadata exceed the budget.
pub fn check(body: &Value, repo_key: &str) -> Result<(), ArtifactoryError> {
    let actual = measure(body, repo_key);
    if actual > BUDGET {
        return Err(ArtifactoryError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            message(actual),
        ));
    }
    Ok(())
}

/// [`check`] for a raw request body (a body that is not JSON is left to the
/// handler's own parser).
pub fn check_bytes(body: &[u8], repo_key: &str) -> Result<(), ArtifactoryError> {
    match serde_json::from_slice::<Value>(body) {
        Ok(v) => check(&v, repo_key),
        Err(_) => Ok(()),
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn patterns(n: usize) -> String {
        (0..n)
            .map(|i| format!("pattern/{i:04}/**"))
            .collect::<Vec<_>>()
            .join(";")
    }

    #[test]
    fn ordinary_configurations_fit() {
        let body = json!({
            "url": "http://localhost:8180/artifactory/t",
            "cronExp": "0 0 5 ? * MON",
            "includePathPrefixPattern": "a/**;b/**",
            "excludePathPrefixPattern": "",
            "enabled": true,
        });
        assert!(check(&body, "repo").is_ok());
        assert!(check(&json!({}), "repo").is_ok());
    }

    #[test]
    fn long_patterns_answer_413_with_the_measured_size() {
        let long = patterns(160);
        let body = json!({"url": "http://h/artifactory/t", "includePathPrefixPattern": long,
                          "excludePathPrefixPattern": long});
        let actual = measure(&body, "r");
        assert_eq!(actual, 2 * long.len() + "http://h/artifactory/t".len() + 1);
        let err = check(&body, "r").unwrap_err();
        assert_eq!(err.status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(err.body()["errors"][0]["message"], json!(message(actual)));
        assert!(message(actual).ends_with(&format!("actual size: {actual} characters.")));
    }

    #[test]
    fn the_budget_boundary_is_inclusive() {
        let fill = |n: usize| json!({"includePathPrefixPattern": "x".repeat(n)});
        assert!(check(&fill(BUDGET - 1), "r").is_ok());
        assert!(check(&fill(BUDGET), "r").is_err());
    }

    #[test]
    fn check_bytes_parses_or_defers() {
        assert!(check_bytes(b"not json", "r").is_ok());
        assert!(check_bytes(br#"{"url":"http://x"}"#, "r").is_ok());
        let big =
            serde_json::to_vec(&json!({"includePathPrefixPattern": "a".repeat(5000)})).unwrap();
        assert_eq!(
            check_bytes(&big, "r").unwrap_err().status,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
}
