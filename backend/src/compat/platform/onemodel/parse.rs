//! A small GraphQL query parser for the OneModel endpoint (plan task 8.2).
//!
//! It reads one anonymous or named `query` operation: selection sets with
//! aliases and arguments, literal values and variables. Fragments,
//! directives, mutations and subscriptions are refused with a GraphQL error
//! message; nothing here allocates without bound (the query text is capped
//! by [`MAX_QUERY_LEN`] and nesting by [`MAX_DEPTH`]).

/// Longest query text accepted.
pub const MAX_QUERY_LEN: usize = 64 * 1024;
/// Deepest nesting of selection sets and values accepted.
pub const MAX_DEPTH: usize = 32;

/// An argument or input value.
#[derive(Debug, Clone, PartialEq)]
pub enum GqlValue {
    Var(String),
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Null,
    Enum(String),
    List(Vec<GqlValue>),
    Object(Vec<(String, GqlValue)>),
    /// A variable's value as the request supplied it.
    Json(serde_json::Value),
}

/// One field of a selection set.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub alias: Option<String>,
    pub name: String,
    pub args: Vec<(String, GqlValue)>,
    pub selection: Vec<Field>,
}

impl Field {
    /// The key of this field in the response.
    pub fn key(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Punct(char),
    Spread,
    Name(String),
    Str(String),
    Int(i64),
    Float(f64),
}

fn describe(t: Option<&Tok>) -> String {
    match t {
        None => "<EOF>".into(),
        Some(Tok::Punct(c)) => format!("\"{c}\""),
        Some(Tok::Spread) => "\"...\"".into(),
        Some(Tok::Name(n)) => format!("Name \"{n}\""),
        Some(Tok::Str(s)) => format!("String \"{s}\""),
        Some(Tok::Int(i)) => format!("Int \"{i}\""),
        Some(Tok::Float(f)) => format!("Float \"{f}\""),
    }
}

fn syntax(msg: impl std::fmt::Display) -> String {
    format!("Syntax Error: {msg}")
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\n' | '\r' | ',' | '\u{feff}' => i += 1,
            '#' => {
                while i < chars.len() && chars[i] != '\n' && chars[i] != '\r' {
                    i += 1;
                }
            }
            '{' | '}' | '(' | ')' | ':' | '!' | '$' | '[' | ']' | '=' | '@' | '|' | '&' => {
                out.push(Tok::Punct(c));
                i += 1;
            }
            '.' => {
                if chars.get(i + 1) == Some(&'.') && chars.get(i + 2) == Some(&'.') {
                    out.push(Tok::Spread);
                    i += 3;
                } else {
                    return Err(syntax("Unexpected \".\"."));
                }
            }
            '"' => {
                if chars.get(i + 1) == Some(&'"') && chars.get(i + 2) == Some(&'"') {
                    return Err(syntax("Block strings are not supported."));
                }
                i += 1;
                let mut s = String::new();
                loop {
                    let Some(&ch) = chars.get(i) else {
                        return Err(syntax("Unterminated string."));
                    };
                    i += 1;
                    match ch {
                        '"' => break,
                        '\n' | '\r' => return Err(syntax("Unterminated string.")),
                        '\\' => {
                            let Some(&e) = chars.get(i) else {
                                return Err(syntax("Unterminated string."));
                            };
                            i += 1;
                            match e {
                                '"' => s.push('"'),
                                '\\' => s.push('\\'),
                                '/' => s.push('/'),
                                'b' => s.push('\u{8}'),
                                'f' => s.push('\u{c}'),
                                'n' => s.push('\n'),
                                'r' => s.push('\r'),
                                't' => s.push('\t'),
                                'u' => {
                                    let hex: String = chars.iter().skip(i).take(4).collect();
                                    let code = u32::from_str_radix(&hex, 16)
                                        .ok()
                                        .filter(|_| hex.len() == 4)
                                        .and_then(char::from_u32)
                                        .ok_or_else(|| {
                                            syntax("Invalid Unicode escape sequence.")
                                        })?;
                                    s.push(code);
                                    i += 4;
                                }
                                other => {
                                    return Err(syntax(format!(
                                        "Invalid character escape sequence: \"\\{other}\"."
                                    )))
                                }
                            }
                        }
                        other => s.push(other),
                    }
                }
                out.push(Tok::Str(s));
            }
            c if c == '-' || c.is_ascii_digit() => {
                let start = i;
                i += 1;
                while i < chars.len()
                    && (chars[i].is_ascii_digit()
                        || matches!(chars[i], '.' | 'e' | 'E' | '+' | '-'))
                {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                if let Ok(n) = text.parse::<i64>() {
                    out.push(Tok::Int(n));
                } else if let Ok(f) = text.parse::<f64>() {
                    out.push(Tok::Float(f));
                } else {
                    return Err(syntax(format!("Invalid number \"{text}\".")));
                }
            }
            c if c == '_' || c.is_ascii_alphabetic() => {
                let start = i;
                while i < chars.len() && (chars[i] == '_' || chars[i].is_ascii_alphanumeric()) {
                    i += 1;
                }
                out.push(Tok::Name(chars[start..i].iter().collect()));
            }
            other => return Err(syntax(format!("Unexpected character: \"{other}\"."))),
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn is_punct(&self, c: char) -> bool {
        self.peek() == Some(&Tok::Punct(c))
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.is_punct(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(syntax(format!(
                "Expected \"{c}\", found {}.",
                describe(self.peek())
            )))
        }
    }

    fn name(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Tok::Name(n)) => Ok(n),
            t => Err(syntax(format!(
                "Expected Name, found {}.",
                describe(t.as_ref())
            ))),
        }
    }

    fn selection_set(&mut self, depth: usize) -> Result<Vec<Field>, String> {
        if depth > MAX_DEPTH {
            return Err("Query is nested too deeply.".into());
        }
        self.expect('{')?;
        let mut fields = Vec::new();
        loop {
            match self.peek() {
                Some(Tok::Punct('}')) => {
                    self.pos += 1;
                    break;
                }
                Some(Tok::Spread) => return Err("Fragments are not supported.".into()),
                Some(Tok::Punct('@')) => return Err("Directives are not supported.".into()),
                _ => fields.push(self.field(depth)?),
            }
        }
        if fields.is_empty() {
            return Err(syntax("Expected Name, found \"}\"."));
        }
        Ok(fields)
    }

    fn field(&mut self, depth: usize) -> Result<Field, String> {
        let first = self.name()?;
        let (alias, name) = if self.is_punct(':') {
            self.pos += 1;
            (Some(first), self.name()?)
        } else {
            (None, first)
        };
        let mut args = Vec::new();
        if self.is_punct('(') {
            self.pos += 1;
            while !self.is_punct(')') {
                let a = self.name()?;
                self.expect(':')?;
                args.push((a, self.value(depth + 1)?));
            }
            self.pos += 1;
            if args.is_empty() {
                return Err(syntax("Expected Name, found \")\"."));
            }
        }
        if self.is_punct('@') {
            return Err("Directives are not supported.".into());
        }
        let selection = if self.is_punct('{') {
            self.selection_set(depth + 1)?
        } else {
            Vec::new()
        };
        Ok(Field {
            alias,
            name,
            args,
            selection,
        })
    }

    fn value(&mut self, depth: usize) -> Result<GqlValue, String> {
        if depth > MAX_DEPTH {
            return Err("Query is nested too deeply.".into());
        }
        match self.next() {
            Some(Tok::Punct('$')) => Ok(GqlValue::Var(self.name()?)),
            Some(Tok::Int(i)) => Ok(GqlValue::Int(i)),
            Some(Tok::Float(f)) => Ok(GqlValue::Float(f)),
            Some(Tok::Str(s)) => Ok(GqlValue::Str(s)),
            Some(Tok::Name(n)) => Ok(match n.as_str() {
                "true" => GqlValue::Bool(true),
                "false" => GqlValue::Bool(false),
                "null" => GqlValue::Null,
                _ => GqlValue::Enum(n),
            }),
            Some(Tok::Punct('[')) => {
                let mut items = Vec::new();
                while !self.is_punct(']') {
                    if self.peek().is_none() {
                        return Err(syntax("Expected \"]\", found <EOF>."));
                    }
                    items.push(self.value(depth + 1)?);
                }
                self.pos += 1;
                Ok(GqlValue::List(items))
            }
            Some(Tok::Punct('{')) => {
                let mut fields = Vec::new();
                while !self.is_punct('}') {
                    let k = self.name()?;
                    self.expect(':')?;
                    fields.push((k, self.value(depth + 1)?));
                }
                self.pos += 1;
                Ok(GqlValue::Object(fields))
            }
            t => Err(syntax(format!("Unexpected {}.", describe(t.as_ref())))),
        }
    }

    /// `($a: T = default, ...)`: types and defaults are read and dropped
    /// (a missing variable resolves to `null`; defaults are applied).
    fn variable_definitions(&mut self) -> Result<Vec<(String, GqlValue)>, String> {
        let mut defaults = Vec::new();
        self.expect('(')?;
        while !self.is_punct(')') {
            self.expect('$')?;
            let v = self.name()?;
            self.expect(':')?;
            self.type_ref(0)?;
            if self.is_punct('=') {
                self.pos += 1;
                defaults.push((v, self.value(1)?));
            }
        }
        self.pos += 1;
        Ok(defaults)
    }

    fn type_ref(&mut self, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("Query is nested too deeply.".into());
        }
        if self.is_punct('[') {
            self.pos += 1;
            self.type_ref(depth + 1)?;
            self.expect(']')?;
        } else {
            self.name()?;
        }
        if self.is_punct('!') {
            self.pos += 1;
        }
        Ok(())
    }
}

/// A parsed operation: its root selection and the variable defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    pub selection: Vec<Field>,
    pub defaults: Vec<(String, GqlValue)>,
}

/// Parse a document holding exactly one query operation.
pub fn parse(src: &str) -> Result<Operation, String> {
    if src.len() > MAX_QUERY_LEN {
        return Err("Query is too large.".into());
    }
    let toks = lex(src)?;
    if toks.is_empty() {
        return Err(syntax("Unexpected <EOF>."));
    }
    let mut p = Parser { toks, pos: 0 };
    let mut defaults = Vec::new();
    match p.peek().cloned() {
        Some(Tok::Name(kw)) if kw == "query" => {
            p.pos += 1;
            if matches!(p.peek(), Some(Tok::Name(_))) {
                p.pos += 1;
            }
            if p.is_punct('(') {
                defaults = p.variable_definitions()?;
            }
        }
        Some(Tok::Name(kw)) if kw == "mutation" => {
            return Err("Schema is not configured to execute mutation operation.".into())
        }
        Some(Tok::Name(kw)) if kw == "subscription" => {
            return Err("Schema is not configured to execute subscription operation.".into())
        }
        Some(Tok::Name(kw)) if kw == "fragment" => {
            return Err("Fragments are not supported.".into())
        }
        _ => {}
    }
    let selection = p.selection_set(0)?;
    if let Some(t) = p.peek() {
        let found = describe(Some(t));
        return Err(if matches!(t, Tok::Punct('{') | Tok::Name(_)) {
            "Only one operation per document is supported.".into()
        } else {
            syntax(format!("Unexpected {found}."))
        });
    }
    Ok(Operation {
        selection,
        defaults,
    })
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_typename_query() {
        let op = parse("{ __typename }").unwrap();
        assert_eq!(op.selection.len(), 1);
        assert_eq!(op.selection[0].name, "__typename");
        assert!(op.selection[0].selection.is_empty());
    }

    #[test]
    fn parses_arguments_aliases_and_nested_selections() {
        let op = parse(
            r#"query Q($k: ID! = "d") { t: __type(name:"GridQueries") { fields { name } }
               grid { searchMonitoringEntities(where:{topologyKey:$k, status:FAILED, n:[1, 2.5, true, null]}, first:5) { totalCount } } }"#,
        )
        .unwrap();
        assert_eq!(op.defaults, vec![("k".into(), GqlValue::Str("d".into()))]);
        let t = &op.selection[0];
        assert_eq!(t.key(), "t");
        assert_eq!(t.name, "__type");
        assert_eq!(
            t.args[0],
            ("name".into(), GqlValue::Str("GridQueries".into()))
        );
        let s = &op.selection[1].selection[0];
        assert_eq!(s.args[1], ("first".into(), GqlValue::Int(5)));
        let GqlValue::Object(w) = &s.args[0].1 else {
            panic!("where is an object")
        };
        assert_eq!(w[0].1, GqlValue::Var("k".into()));
        assert_eq!(w[1].1, GqlValue::Enum("FAILED".into()));
        assert_eq!(
            w[2].1,
            GqlValue::List(vec![
                GqlValue::Int(1),
                GqlValue::Float(2.5),
                GqlValue::Bool(true),
                GqlValue::Null
            ])
        );
    }

    #[test]
    fn string_escapes_are_decoded() {
        let op = parse(r#"{ __type(name: "a\"b\u0041\n") { name } }"#).unwrap();
        assert_eq!(op.selection[0].args[0].1, GqlValue::Str("a\"bA\n".into()));
    }

    #[test]
    fn refuses_what_it_does_not_support() {
        for (q, want) in [
            ("mutation { x }", "mutation"),
            ("subscription { x }", "subscription"),
            ("{ ...F } fragment F on Query { x }", "Fragments"),
            ("{ x @skip(if: true) }", "Directives"),
            ("{ x } { y }", "one operation"),
            ("", "Syntax Error"),
            ("{ }", "Syntax Error"),
            ("{ x", "Syntax Error"),
            ("{ x(a: ) }", "Syntax Error"),
            ("{ x(a: \"open) }", "Unterminated"),
            ("{ x ~ }", "Unexpected character"),
        ] {
            let err = parse(q).unwrap_err();
            assert!(err.contains(want), "{q}: {err}");
        }
    }

    #[test]
    fn depth_and_size_are_bounded() {
        let deep = format!(
            "{}{}",
            "{ a ".repeat(MAX_DEPTH + 2),
            "}".repeat(MAX_DEPTH + 2)
        );
        assert!(parse(&deep).unwrap_err().contains("too deeply"));
        let deep_value = format!("{{ a(x: {}1{}) }}", "[".repeat(40), "]".repeat(40));
        assert!(parse(&deep_value).unwrap_err().contains("too deeply"));
        let big = format!("{{ a(x: \"{}\") }}", "y".repeat(MAX_QUERY_LEN));
        assert!(parse(&big).unwrap_err().contains("too large"));
    }
}
