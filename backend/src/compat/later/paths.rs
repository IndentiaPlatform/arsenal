//! Deploy path characters (REQ-LATER-MISC-006, hook H4 in
//! `compat/content/mod.rs::content()`).
//!
//! The original refuses a deploy whose path contains `|`, `*`, `?` or `"`
//! with `400 "Invalid path. '<c>' is not a valid name character:
//! <repo>/<path>"`, and one with a segment ending in a space followed by a
//! slash with `400 "Path cannot have a slash after a space: <repo>/<path>"`.

use axum::response::{IntoResponse, Response};

use crate::compat::error::ArtifactoryError;

/// Characters a deployed path may not contain.
const INVALID: [char; 4] = ['|', '*', '?', '"'];

/// The refusal text for a deploy of `path` into `repo`, if any. `path` is
/// the decoded repository-relative path.
pub fn invalid_reason(repo: &str, path: &str) -> Option<String> {
    let full = format!("{repo}/{path}");
    if let Some(c) = path.chars().find(|c| INVALID.contains(c)) {
        return Some(format!(
            "Invalid path. '{c}' is not a valid name character: {full}"
        ));
    }
    if path.contains(" /") {
        return Some(format!("Path cannot have a slash after a space: {full}"));
    }
    None
}

/// H4: the 400 refusal of a deploy whose path the original would not accept.
pub fn refuse_deploy(repo: &str, path: &str) -> Option<Response> {
    invalid_reason(repo, path).map(|m| ArtifactoryError::bad_request(m).into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_invalid_character_is_named() {
        for c in INVALID {
            let p = format!("a{c}b.txt");
            assert_eq!(
                invalid_reason("r", &p).unwrap(),
                format!("Invalid path. '{c}' is not a valid name character: r/{p}")
            );
        }
    }

    #[test]
    fn first_invalid_character_wins() {
        let m = invalid_reason("r", "x/a?b*c").unwrap();
        assert!(m.starts_with("Invalid path. '?' is"), "{m}");
    }

    #[test]
    fn space_before_slash_is_refused() {
        assert_eq!(
            invalid_reason("r", "sp /x.txt").unwrap(),
            "Path cannot have a slash after a space: r/sp /x.txt"
        );
    }

    #[test]
    fn ordinary_names_pass() {
        for p in [
            "ok-name.txt",
            "dir/a b.txt",
            "a/ b/c",
            "x+y=z@1.txt",
            "trailing ",
        ] {
            assert!(invalid_reason("r", p).is_none(), "{p}");
        }
    }

    #[test]
    fn refusal_is_400() {
        let r = refuse_deploy("r", "a|b").unwrap();
        assert_eq!(r.status(), axum::http::StatusCode::BAD_REQUEST);
        assert!(refuse_deploy("r", "ab").is_none());
    }
}
