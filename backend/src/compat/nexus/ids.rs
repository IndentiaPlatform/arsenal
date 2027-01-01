//! Nexus asset and component ids (N3.1 codec): url-safe, unpadded base64 of
//! `<repository>:<hex>`, where `<hex>` is the simple (dash-less) hex of the
//! native row id. Nexus clients treat the id as opaque, but they round-trip
//! it through `/v1/assets/{id}` and `/v1/components/{id}`, so it must decode
//! back to the repository and the native row.

use axum::http::StatusCode;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use uuid::Uuid;

use super::error::{NexusError, NexusResult};

/// The id of native row `id` in repository `repo`.
pub fn encode(repo: &str, id: Uuid) -> String {
    URL_SAFE_NO_PAD.encode(format!("{repo}:{}", id.simple()))
}

/// The repository name and native row id behind `token`; `None` when the
/// token is not an id this codec produced.
pub fn decode(token: &str) -> Option<(String, Uuid)> {
    let raw = URL_SAFE_NO_PAD.decode(token.trim_end_matches('=')).ok()?;
    let text = String::from_utf8(raw).ok()?;
    let (repo, hex) = text.rsplit_once(':')?;
    if repo.is_empty() || hex.len() != 32 {
        return None;
    }
    Some((repo.to_string(), Uuid::parse_str(hex).ok()?))
}

/// [`decode`] for a path parameter of `/v1/assets/{id}` and
/// `/v1/components/{id}`: a token that does not decode is Nexus's Siesta
/// `422` (the oracle answers the id `bad` that way). A well-formed
/// `<repo>:<hex>` whose hex is no native row id (another length) names
/// nothing: Siesta `404`, like a well-formed id of an unknown row, which is
/// the caller's `404`.
pub fn decode_param(token: &str) -> NexusResult<(String, Uuid)> {
    if let Some(found) = decode(token) {
        return Ok(found);
    }
    let well_formed = URL_SAFE_NO_PAD
        .decode(token.trim_end_matches('='))
        .ok()
        .and_then(|raw| String::from_utf8(raw).ok())
        .and_then(|text| {
            let (repo, hex) = text.rsplit_once(':')?;
            Some(!repo.is_empty() && !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .unwrap_or(false);
    Err(NexusError::siesta(if well_formed {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    }))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_is_url_safe() {
        let id = Uuid::parse_str("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap();
        let t = encode("maven-releases", id);
        assert!(!t.contains(['=', '+', '/']), "{t}");
        assert_eq!(decode(&t), Some(("maven-releases".to_string(), id)));
        // the plain text is `<repo>:<hex>`
        assert_eq!(
            String::from_utf8(URL_SAFE_NO_PAD.decode(&t).unwrap()).unwrap(),
            "maven-releases:0f8fad5bd9cb469fa16570867728950e"
        );
    }

    #[test]
    fn a_repository_name_with_a_colon_still_decodes() {
        let id = Uuid::new_v4();
        assert_eq!(decode(&encode("a:b", id)), Some(("a:b".to_string(), id)));
    }

    #[test]
    fn an_undecodable_path_id_is_a_siesta_422() {
        let err = decode_param("bad").unwrap_err();
        assert_eq!(err, NexusError::siesta(StatusCode::UNPROCESSABLE_ENTITY));
        assert_eq!(err.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let id = Uuid::new_v4();
        assert_eq!(decode_param(&encode("r", id)), Ok(("r".to_string(), id)));
    }

    #[test]
    fn a_well_formed_id_of_no_row_is_a_siesta_404() {
        // the conformance probe: base64 of "<repo>:00000000" (padding kept off)
        let short = URL_SAFE_NO_PAD.encode("r:00000000");
        assert_eq!(
            decode_param(&short).unwrap_err().status(),
            StatusCode::NOT_FOUND
        );
        let not_hex = URL_SAFE_NO_PAD.encode("r:zz");
        assert_eq!(
            decode_param(&not_hex).unwrap_err().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[test]
    fn garbage_is_refused() {
        for bad in [
            "",
            "!!!",
            "bm9jb2xvbg",                                                  // "nocolon"
            &URL_SAFE_NO_PAD.encode("r:xyz"),                              // hex too short
            &URL_SAFE_NO_PAD.encode(":0f8fad5bd9cb469fa16570867728950e"),  // no repo
            &URL_SAFE_NO_PAD.encode("r:zz8fad5bd9cb469fa16570867728950e"), // not hex
        ] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }
}
