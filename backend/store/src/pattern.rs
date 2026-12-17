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
