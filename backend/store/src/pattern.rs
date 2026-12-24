//! Keep the registry's documented word boundaries stable across the cutover.
//! Walk escapes in pairs so an escaped backslash stays a literal backslash.
pub fn registry_pattern(pattern: &str) -> Result<regex::Regex, regex::Error> {
    let mut translated = String::with_capacity(pattern.len());
    let mut chars = pattern.char_indices();
    while let Some((index, c)) = chars.next() {
        if c != '\\' {
            let tail = &pattern[index..];
            if c == '(' && (tail.starts_with("(?P<") || index > 0 && tail.starts_with("(?i)")) {
                return Err(regex::Error::Syntax(
                    "unsupported group or flag position".into(),
                ));
            }
            translated.push(c);
            continue;
        }
        let Some((_, escape)) = chars.next() else {
            return Err(regex::Error::Syntax("trailing escape".into()));
        };
        match escape {
            'y' => translated.push_str(r"\b"),
            'Y' => translated.push_str(r"\B"),
            'm' => translated.push_str(r"\b{start}"),
            'M' => translated.push_str(r"\b{end}"),
            'Z' => translated.push_str(r"\z"),
            'z' | 'p' | 'P' => {
                return Err(regex::Error::Syntax("unsupported registry escape".into()));
            }
            _ => {
                translated.push('\\');
                translated.push(escape);
            }
        }
    }
    regex::RegexBuilder::new(&translated)
        .size_limit(1024 * 1024)
        .build()
}

/// Patterns compiled per thread, at most this many before the cache is reset.
const PATTERN_CACHE_LIMIT: usize = 256;

/// Whether `text` matches [`registry_pattern`]`(pattern)`, compiling each
/// distinct pattern once per thread. `LIKE` and the regex operators evaluate a
/// constant pattern for every row, and compiling it each time cost more than
/// the scan (a 53k-row `NOT LIKE` filter spent seconds in the regex compiler).
/// The cached `Regex` is used in place: a clone would start with a cold match
/// cache. Errors are not cached.
pub(crate) fn pattern_matches(pattern: &str, text: &str) -> Result<bool, regex::Error> {
    use std::{cell::RefCell, collections::HashMap};
    thread_local! {
        static CACHE: RefCell<HashMap<String, regex::Regex>> = RefCell::new(HashMap::new());
    }
    CACHE.with(|cache| {
        if let Some(r) = cache.borrow().get(pattern) {
            return Ok(r.is_match(text));
        }
        let r = registry_pattern(pattern)?;
        let matched = r.is_match(text);
        let mut cache = cache.borrow_mut();
        if cache.len() >= PATTERN_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(pattern.to_owned(), r);
        Ok(matched)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_patterns_match_past_the_cache_limit() {
        for i in 0..(PATTERN_CACHE_LIMIT * 2 + 7) {
            let p = format!("(?i)^a{i}$");
            for _ in 0..2 {
                assert!(pattern_matches(&p, &format!("A{i}")).unwrap());
                assert!(!pattern_matches(&p, &format!("a{i}x")).unwrap());
            }
        }
        assert!(pattern_matches("(", "x").is_err());
        assert!(pattern_matches("(", "x").is_err());
        assert!(pattern_matches(r"\z", "x").is_err());
    }
}
