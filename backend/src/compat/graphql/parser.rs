//! A GraphQL executable-document parser: operations (shorthand `{ .. }` or
//! `query Name($v: T = default) { .. }`), fields with aliases, arguments and
//! directives, fragment spreads, inline fragments and fragment definitions.
//!
//! Only what a client sends to the OneModel and metadata endpoints is
//! modelled; type system definitions (SDL) are refused.

use std::collections::HashMap;

/// A literal or variable argument value.
#[derive(Debug, Clone, PartialEq)]
pub enum GValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Enum(String),
    List(Vec<GValue>),
    Object(Vec<(String, GValue)>),
    Var(String),
}

/// `@name(args)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Directive {
    pub name: String,
    pub args: Vec<(String, GValue)>,
}

/// One selected field.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub alias: Option<String>,
    pub name: String,
    pub args: Vec<(String, GValue)>,
    pub directives: Vec<Directive>,
    pub selection: Vec<Selection>,
}

impl Field {
    /// The key of this field in the response.
    pub fn key(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.name)
    }
}

/// One entry of a selection set.
#[derive(Debug, Clone, PartialEq)]
pub enum Selection {
    Field(Field),
    /// `...Name @dir`
    Spread(String, Vec<Directive>),
    /// `... on Type @dir { .. }`
    Inline(Option<String>, Vec<Directive>, Vec<Selection>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Query,
    Mutation,
    Subscription,
}

/// `$name: Type = default`.
#[derive(Debug, Clone, PartialEq)]
pub struct VarDef {
    pub name: String,
    pub default: Option<GValue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    pub kind: OpKind,
    pub name: Option<String>,
    pub vars: Vec<VarDef>,
    pub selection: Vec<Selection>,
}

/// A fragment definition: type condition and selection.
#[derive(Debug, Clone, PartialEq)]
pub struct Fragment {
    pub on: String,
    pub selection: Vec<Selection>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Document {
    pub operations: Vec<Operation>,
    pub fragments: HashMap<String, Fragment>,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Punct(char),
    Spread,
    Name(String),
    Int(i64),
    Float(f64),
    Str(String),
    Eof,
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Punct(c) => format!("\"{c}\""),
        Tok::Spread => "\"...\"".into(),
        Tok::Name(n) => format!("Name \"{n}\""),
        Tok::Int(i) => format!("Int \"{i}\""),
        Tok::Float(f) => format!("Float \"{f}\""),
        Tok::Str(s) => format!("String \"{s}\""),
        Tok::Eof => "<EOF>".into(),
    }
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
            '{' | '}' | '(' | ')' | '[' | ']' | ':' | '!' | '$' | '=' | '@' | '|' | '&' => {
                out.push(Tok::Punct(c));
                i += 1;
            }
            '.' => {
                if chars.get(i + 1) == Some(&'.') && chars.get(i + 2) == Some(&'.') {
                    out.push(Tok::Spread);
                    i += 3;
                } else {
                    return Err("Syntax Error: Unexpected \".\"".into());
                }
            }
            '"' => {
                let (s, next) = lex_string(&chars, i)?;
                out.push(Tok::Str(s));
                i = next;
            }
            c if c == '-' || c.is_ascii_digit() => {
                let start = i;
                i += 1;
                let mut float = false;
                while i < chars.len() {
                    let d = chars[i];
                    if d.is_ascii_digit() {
                        i += 1;
                    } else if matches!(d, '.' | 'e' | 'E')
                        || (matches!(d, '+' | '-') && matches!(chars[i - 1], 'e' | 'E'))
                    {
                        float = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                let text: String = chars[start..i].iter().collect();
                let tok = if float {
                    text.parse().map(Tok::Float)
                } else {
                    text.parse::<i64>()
                        .map(Tok::Int)
                        .map_err(|_| ())
                        .or_else(|_| text.parse().map(Tok::Float))
                };
                out.push(tok.map_err(|_| format!("Syntax Error: Invalid number \"{text}\""))?);
            }
            c if c == '_' || c.is_ascii_alphabetic() => {
                let start = i;
                while i < chars.len() && (chars[i] == '_' || chars[i].is_ascii_alphanumeric()) {
                    i += 1;
                }
                out.push(Tok::Name(chars[start..i].iter().collect()));
            }
            other => return Err(format!("Syntax Error: Unexpected character \"{other}\"")),
        }
    }
    out.push(Tok::Eof);
    Ok(out)
}

/// A `"..."` or `"""..."""` string starting at `i`; returns the value and the
/// index after the closing quote.
fn lex_string(chars: &[char], i: usize) -> Result<(String, usize), String> {
    let unterminated = || "Syntax Error: Unterminated string.".to_string();
    if chars.get(i + 1) == Some(&'"') && chars.get(i + 2) == Some(&'"') {
        let mut j = i + 3;
        let mut s = String::new();
        while j < chars.len() {
            if chars.get(j) == Some(&'"')
                && chars.get(j + 1) == Some(&'"')
                && chars.get(j + 2) == Some(&'"')
            {
                return Ok((s.trim().to_string(), j + 3));
            }
            s.push(*chars.get(j).ok_or_else(unterminated)?);
            j += 1;
        }
        return Err(unterminated());
    }
    let mut j = i + 1;
    let mut s = String::new();
    loop {
        let c = *chars.get(j).ok_or_else(unterminated)?;
        match c {
            '"' => return Ok((s, j + 1)),
            '\n' | '\r' => return Err(unterminated()),
            '\\' => {
                let e = *chars.get(j + 1).ok_or_else(unterminated)?;
                j += 2;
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
                        let hex: String = chars
                            .get(j..j + 4)
                            .ok_or_else(unterminated)?
                            .iter()
                            .collect();
                        let code = u32::from_str_radix(&hex, 16).map_err(|_| {
                            format!("Syntax Error: Invalid unicode escape \"\\u{hex}\"")
                        })?;
                        s.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        j += 4;
                    }
                    other => return Err(format!("Syntax Error: Invalid escape \"\\{other}\"")),
                }
            }
            c => {
                s.push(c);
                j += 1;
            }
        }
    }
}

/// Deepest nesting of selection sets, list/object values and list types the
/// parser accepts: the parser recurses, and a stack overflow aborts the
/// whole process.
pub const MAX_NESTING: usize = 64;

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
}

impl Parser {
    /// Enter one nesting level, refusing to go past [`MAX_NESTING`].
    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err(format!(
                "Syntax Error: Document nests deeper than {MAX_NESTING} levels"
            ));
        }
        Ok(())
    }

    /// Run `f` one nesting level deeper.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        self.enter()?;
        let out = f(self);
        self.depth -= 1;
        out
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.pos]
    }

    fn next(&mut self) -> Tok {
        let t = self.toks[self.pos].clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn unexpected<T>(&self, want: &str) -> Result<T, String> {
        Err(format!(
            "Syntax Error: Expected {want}, found {}",
            describe(self.peek())
        ))
    }

    fn is_punct(&self, c: char) -> bool {
        self.peek() == &Tok::Punct(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.is_punct(c) {
            self.next();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.eat(c) {
            Ok(())
        } else {
            self.unexpected(&format!("\"{c}\""))
        }
    }

    fn name(&mut self) -> Result<String, String> {
        match self.peek().clone() {
            Tok::Name(n) => {
                self.next();
                Ok(n)
            }
            _ => self.unexpected("Name"),
        }
    }

    fn document(&mut self) -> Result<Document, String> {
        let mut doc = Document::default();
        while self.peek() != &Tok::Eof {
            match self.peek().clone() {
                Tok::Punct('{') => doc.operations.push(Operation {
                    kind: OpKind::Query,
                    name: None,
                    vars: Vec::new(),
                    selection: self.selection_set()?,
                }),
                Tok::Name(n) if n == "fragment" => {
                    self.next();
                    let name = self.name()?;
                    match self.next() {
                        Tok::Name(on) if on == "on" => {}
                        _ => return Err("Syntax Error: Expected \"on\"".into()),
                    }
                    let on = self.name()?;
                    self.directives()?;
                    let selection = self.selection_set()?;
                    doc.fragments.insert(name, Fragment { on, selection });
                }
                Tok::Name(n) if matches!(n.as_str(), "query" | "mutation" | "subscription") => {
                    self.next();
                    let kind = match n.as_str() {
                        "query" => OpKind::Query,
                        "mutation" => OpKind::Mutation,
                        _ => OpKind::Subscription,
                    };
                    let name = match self.peek() {
                        Tok::Name(_) => Some(self.name()?),
                        _ => None,
                    };
                    let vars = if self.is_punct('(') {
                        self.var_defs()?
                    } else {
                        Vec::new()
                    };
                    self.directives()?;
                    let selection = self.selection_set()?;
                    doc.operations.push(Operation {
                        kind,
                        name,
                        vars,
                        selection,
                    });
                }
                _ => return self.unexpected("Name"),
            }
        }
        Ok(doc)
    }

    fn var_defs(&mut self) -> Result<Vec<VarDef>, String> {
        self.expect('(')?;
        let mut out = Vec::new();
        while !self.eat(')') {
            self.expect('$')?;
            let name = self.name()?;
            self.expect(':')?;
            self.type_ref()?;
            let default = if self.eat('=') {
                Some(self.value(true)?)
            } else {
                None
            };
            self.directives()?;
            out.push(VarDef { name, default });
        }
        Ok(out)
    }

    fn type_ref(&mut self) -> Result<(), String> {
        if self.eat('[') {
            self.nested(Self::type_ref)?;
            self.expect(']')?;
        } else {
            self.name()?;
        }
        self.eat('!');
        Ok(())
    }

    fn selection_set(&mut self) -> Result<Vec<Selection>, String> {
        self.nested(Self::selection_set_inner)
    }

    fn selection_set_inner(&mut self) -> Result<Vec<Selection>, String> {
        self.expect('{')?;
        let mut out = Vec::new();
        loop {
            if self.eat('}') {
                if out.is_empty() {
                    return self.unexpected("Name");
                }
                return Ok(out);
            }
            out.push(self.selection()?);
        }
    }

    fn selection(&mut self) -> Result<Selection, String> {
        if self.peek() == &Tok::Spread {
            self.next();
            match self.peek().clone() {
                Tok::Name(n) if n != "on" => {
                    self.next();
                    let dirs = self.directives()?;
                    return Ok(Selection::Spread(n, dirs));
                }
                Tok::Name(_) => {
                    self.next();
                    let on = self.name()?;
                    let dirs = self.directives()?;
                    let sel = self.selection_set()?;
                    return Ok(Selection::Inline(Some(on), dirs, sel));
                }
                _ => {
                    let dirs = self.directives()?;
                    let sel = self.selection_set()?;
                    return Ok(Selection::Inline(None, dirs, sel));
                }
            }
        }
        let first = self.name()?;
        let (alias, name) = if self.eat(':') {
            (Some(first), self.name()?)
        } else {
            (None, first)
        };
        let args = if self.is_punct('(') {
            self.arguments(false)?
        } else {
            Vec::new()
        };
        let directives = self.directives()?;
        let selection = if self.is_punct('{') {
            self.selection_set()?
        } else {
            Vec::new()
        };
        Ok(Selection::Field(Field {
            alias,
            name,
            args,
            directives,
            selection,
        }))
    }

    fn arguments(&mut self, constant: bool) -> Result<Vec<(String, GValue)>, String> {
        self.expect('(')?;
        let mut out = Vec::new();
        while !self.eat(')') {
            let n = self.name()?;
            self.expect(':')?;
            out.push((n, self.value(constant)?));
        }
        Ok(out)
    }

    fn directives(&mut self) -> Result<Vec<Directive>, String> {
        let mut out = Vec::new();
        while self.eat('@') {
            let name = self.name()?;
            let args = if self.is_punct('(') {
                self.arguments(false)?
            } else {
                Vec::new()
            };
            out.push(Directive { name, args });
        }
        Ok(out)
    }

    fn value(&mut self, constant: bool) -> Result<GValue, String> {
        self.nested(|p| p.value_inner(constant))
    }

    fn value_inner(&mut self, constant: bool) -> Result<GValue, String> {
        match self.next() {
            Tok::Punct('$') if !constant => Ok(GValue::Var(self.name()?)),
            Tok::Int(i) => Ok(GValue::Int(i)),
            Tok::Float(f) => Ok(GValue::Float(f)),
            Tok::Str(s) => Ok(GValue::Str(s)),
            Tok::Name(n) => Ok(match n.as_str() {
                "true" => GValue::Bool(true),
                "false" => GValue::Bool(false),
                "null" => GValue::Null,
                _ => GValue::Enum(n),
            }),
            Tok::Punct('[') => {
                let mut items = Vec::new();
                while !self.eat(']') {
                    items.push(self.value(constant)?);
                }
                Ok(GValue::List(items))
            }
            Tok::Punct('{') => {
                let mut fields = Vec::new();
                while !self.eat('}') {
                    let n = self.name()?;
                    self.expect(':')?;
                    fields.push((n, self.value(constant)?));
                }
                Ok(GValue::Object(fields))
            }
            t => Err(format!("Syntax Error: Unexpected {}", describe(&t))),
        }
    }
}

/// Parse an executable document.
pub fn parse(src: &str) -> Result<Document, String> {
    let toks = lex(src)?;
    let mut p = Parser {
        toks,
        pos: 0,
        depth: 0,
    };
    if p.peek() == &Tok::Eof {
        return Err("Syntax Error: Unexpected <EOF>".into());
    }
    p.document()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn field(sel: &Selection) -> &Field {
        match sel {
            Selection::Field(f) => f,
            other => panic!("not a field: {other:?}"),
        }
    }

    #[test]
    fn shorthand_query_with_nested_arguments() {
        let doc = parse(
            r#"{ storedPackages { a: searchPackages(where:{name:"x\"y", typeIn:[npm "maven"]}, first:5) { totalCount } } }"#,
        )
        .unwrap();
        let op = &doc.operations[0];
        assert_eq!(op.kind, OpKind::Query);
        let sp = field(&op.selection[0]);
        assert_eq!(sp.name, "storedPackages");
        let search = field(&sp.selection[0]);
        assert_eq!(search.key(), "a");
        assert_eq!(search.name, "searchPackages");
        assert_eq!(
            search.args,
            vec![
                (
                    "where".into(),
                    GValue::Object(vec![
                        ("name".into(), GValue::Str("x\"y".into())),
                        (
                            "typeIn".into(),
                            GValue::List(vec![
                                GValue::Enum("npm".into()),
                                GValue::Str("maven".into())
                            ])
                        ),
                    ])
                ),
                ("first".into(), GValue::Int(5)),
            ]
        );
    }

    #[test]
    fn named_operation_variables_fragments_and_directives() {
        let doc = parse(
            "# comment\nquery Q($n: String!, $f: Int = 3) { x(n: $n, first: $f) @include(if: true) { ...F ... on T { y } } }\nfragment F on T { z }",
        )
        .unwrap();
        let op = &doc.operations[0];
        assert_eq!(op.name.as_deref(), Some("Q"));
        assert_eq!(op.vars.len(), 2);
        assert_eq!(op.vars[1].default, Some(GValue::Int(3)));
        let x = field(&op.selection[0]);
        assert_eq!(x.args[0].1, GValue::Var("n".into()));
        assert_eq!(x.directives[0].name, "include");
        assert!(matches!(&x.selection[0], Selection::Spread(n, _) if n == "F"));
        assert!(matches!(&x.selection[1], Selection::Inline(Some(t), _, _) if t == "T"));
        assert_eq!(doc.fragments["F"].on, "T");
    }

    #[test]
    fn deep_nesting_is_refused_not_recursed() {
        let deep = format!("{{{}{}", "a {".repeat(10_000), "}".repeat(10_001));
        assert!(parse(&deep).unwrap_err().contains("nests deeper"));
        let value = format!("{{ a(x: {}1{}) }}", "[".repeat(10_000), "]".repeat(10_000));
        assert!(parse(&value).unwrap_err().contains("nests deeper"));
        let ty = format!(
            "query($v: {}Int{}) {{ a }}",
            "[".repeat(10_000),
            "]".repeat(10_000)
        );
        assert!(parse(&ty).unwrap_err().contains("nests deeper"));
        let ok = format!(
            "{{{}b{}",
            "a {".repeat(MAX_NESTING - 1),
            "}".repeat(MAX_NESTING)
        );
        assert!(parse(&ok).is_ok());
    }

    #[test]
    fn syntax_errors_are_reported() {
        assert!(parse("").is_err());
        assert!(parse("{ a(").is_err());
        assert!(parse("{ }").is_err());
        assert!(parse("{ a \"unterminated }").is_err());
        assert!(parse("type Query { a: Int }").is_err());
    }

    #[test]
    fn numbers_and_block_strings() {
        let doc = parse(r#"{ a(i: -3, f: 1.5e2, s: """ hi """) }"#).unwrap();
        let a = field(&doc.operations[0].selection[0]);
        assert_eq!(a.args[0].1, GValue::Int(-3));
        assert_eq!(a.args[1].1, GValue::Float(150.0));
        assert_eq!(a.args[2].1, GValue::Str("hi".into()));
    }
}
