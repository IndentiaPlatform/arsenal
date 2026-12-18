//! Shared normalization for service writes and registry projections.
pub fn strip_url_userinfo_textual(url: &str) -> (String, bool) {
    let scheme_len = url.find(':').filter(|&i| {
        let scheme = &url[..i];
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let (prefix_len, special) = match scheme_len {
        Some(i) => {
            let slashes = url[i + 1..]
                .bytes()
                .take_while(|b| *b == b'/' || *b == b'\\')
                .count();
            let special = matches!(
                url[..i].to_ascii_lowercase().as_str(),
                "http" | "https" | "ws" | "wss" | "ftp"
            );
            // A non-special scheme only counts with a `//` authority marker;
            // otherwise `user:pass@host/x` (no scheme at all) would keep its
            // username as a "scheme".
            if special || url[i + 1..].starts_with("//") {
                (i + 1 + slashes, special)
            } else {
                (0, false)
            }
        }
        None if url.starts_with("//") => (2, false),
        None => (0, false),
    };
    let (prefix, rest) = url.split_at(prefix_len);
    let authority_end = rest
        .find(|c: char| matches!(c, '/' | '?' | '#') || (special && c == '\\'))
        .unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    match authority.rfind('@') {
        Some(at) => (format!("{prefix}{}{tail}", &authority[at + 1..]), at > 0),
        None => (url.to_string(), false),
    }
}

pub fn normalize_upstream_url(url: &str) -> String {
    let trimmed = url.trim_matches(|c: char| c.is_ascii_whitespace());
    let (stripped, _) = strip_url_userinfo_textual(trimmed);
    lowercase_scheme_authority(&stripped)
        .trim_end_matches('/')
        .to_string()
}

/// Lowercase `scheme://authority` (the authority running to the first `/`)
/// when `url` starts with a scheme followed by `://`; anything else is
/// returned unchanged. The SQL side matches
/// `^[a-zA-Z][a-zA-Z0-9+.-]*://[^/]*`.
fn lowercase_scheme_authority(url: &str) -> String {
    let Some(sep) = url.find("://") else {
        return url.to_string();
    };
    let scheme = &url[..sep];
    let scheme_ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    if !scheme_ok {
        return url.to_string();
    }
    let start = sep + 3;
    let end = url[start..].find('/').map_or(url.len(), |rel| start + rel);
    format!("{}{}", url[..end].to_ascii_lowercase(), &url[end..])
}
