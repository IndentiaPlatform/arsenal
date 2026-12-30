//! CSEL, the content selector expression language (REQ-NEXUS-SECURITY-022,
//! 051, 052).
//!
//! Nexus parses a CSEL expression with the JEXL grammar and then walks the
//! tree, refusing every node outside the CSEL subset. This module mirrors
//! both steps closely enough to reproduce the error texts and positions:
//!
//! - **parsing**: a JEXL-shaped precedence parser. A syntax error names the
//!   offending token (`''` at the end of the input) and its position;
//! - **validation**: a pre-order walk. Only `and`/`&&`, `or`/`||`, `==`,
//!   `!=`, `=~` (full regex match), `=^` (starts with), the identifiers
//!   `format` and `path` and string literals are accepted. A binary or unary
//!   node is positioned, as JJTree's definite nodes are, at the first token of
//!   its last operand; a reference (`a.b`, `f()`) at its first token.
//!
//! The expression in the error texts has its string literals re-quoted with
//! single quotes (an embedded `'` written `\'`).

use regex::Regex;

/// The identifiers a CSEL expression may use.
pub const IDENTIFIERS: &str = "[format, path]";
const NOT_SUPPORTED: &str = "Expression not supported in CSEL selector";

/// A position in the expression (1-based line and column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pos {
    line: usize,
    col: usize,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Ident(String),
    Str(String),
    /// Numbers, `true`, `false`, `null`.
    Literal,
    Op(&'static str),
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    image: String,
    pos: Pos,
    /// Char offsets `[start, end)` in the expression.
    span: (usize, usize),
}

/// Operators, longest first so the lexer is greedy (`===` is `==` `=`).
const OPERATORS: &[&str] = &[
    "==", "!=", "=~", "!~", "=^", "!^", "=$", "!$", ">=", "<=", "&&", "||", "=", ">", "<", "!",
    "(", ")", ".", ",", "[", "]", "{", "}", "+", "-", "*", "/", "%", "?", ":", ";", "&", "|", "^",
    "~",
];

/// A syntax error: the offending token's image and position.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParseError {
    image: String,
    pos: Pos,
}

fn lex(expr: &str) -> Result<Vec<Token>, ParseError> {
    let chars: Vec<char> = expr.chars().collect();
    // Position of every char, and of the end of the input (the last char
    // read, as JavaCC reports the EOF token).
    let mut positions = Vec::with_capacity(chars.len());
    let (mut line, mut col) = (1usize, 0usize);
    for &c in &chars {
        col += 1;
        positions.push(Pos { line, col });
        if c == '\n' {
            line += 1;
            col = 0;
        }
    }
    let eof = positions.last().copied().unwrap_or(Pos { line: 1, col: 1 });

    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let kind = if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            match word.as_str() {
                "and" => Kind::Op("&&"),
                "or" => Kind::Op("||"),
                "not" => Kind::Op("!"),
                "eq" => Kind::Op("=="),
                "ne" => Kind::Op("!="),
                "lt" => Kind::Op("<"),
                "gt" => Kind::Op(">"),
                "le" => Kind::Op("<="),
                "ge" => Kind::Op(">="),
                "true" | "false" | "null" => Kind::Literal,
                _ => Kind::Ident(word),
            }
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            Kind::Literal
        } else if c == '"' || c == '\'' {
            i += 1;
            let mut value = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                i += 1;
                if ch == c {
                    closed = true;
                    break;
                }
                if ch == '\\' && i < chars.len() {
                    // JEXL keeps the backslash unless it escapes the quote
                    // or itself.
                    let next = chars[i];
                    i += 1;
                    if next != c && next != '\\' {
                        value.push('\\');
                    }
                    value.push(next);
                    continue;
                }
                value.push(ch);
            }
            if !closed {
                return Err(ParseError {
                    image: chars[start..].iter().collect(),
                    pos: positions[start],
                });
            }
            Kind::Str(value)
        } else {
            let rest: String = chars[i..chars.len().min(i + 2)].iter().collect();
            let Some(op) = OPERATORS.iter().find(|op| rest.starts_with(**op)) else {
                return Err(ParseError {
                    image: c.to_string(),
                    pos: positions[i],
                });
            };
            i += op.chars().count();
            Kind::Op(op)
        };
        out.push(Token {
            kind,
            image: chars[start..i].iter().collect(),
            pos: positions[start],
            span: (start, i),
        });
    }
    out.push(Token {
        kind: Kind::Eof,
        image: String::new(),
        pos: eof,
        span: (chars.len(), chars.len()),
    });
    Ok(out)
}

// ---------------------------------------------------------------------- tree

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cmp {
    Eq,
    Ne,
    Matches,
    StartsWith,
}

#[derive(Debug, Clone)]
enum Node {
    And(Box<Node>, Box<Node>),
    Or(Box<Node>, Box<Node>),
    Cmp {
        op: Cmp,
        pos: Pos,
        left: Box<Node>,
        right: Box<Node>,
        /// The compiled pattern of `=~` with a literal right side.
        regex: Option<Result<Regex, String>>,
    },
    Ident(String, Pos),
    Str(String, Pos),
    Unsupported(Pos),
}

struct Parser {
    toks: Vec<Token>,
    at: usize,
}

type Parsed = Result<Node, ParseError>;

impl Parser {
    fn peek(&self) -> &Token {
        &self.toks[self.at]
    }

    fn peek_op(&self, ops: &[&str]) -> Option<&'static str> {
        match self.peek().kind {
            Kind::Op(op) if ops.contains(&op) => Some(op),
            _ => None,
        }
    }

    fn bump(&mut self) -> Token {
        let t = self.toks[self.at].clone();
        if self.at + 1 < self.toks.len() {
            self.at += 1;
        }
        t
    }

    fn error(&self) -> ParseError {
        let t = self.peek();
        ParseError {
            image: t.image.clone(),
            pos: t.pos,
        }
    }

    fn expect(&mut self, op: &str) -> Result<(), ParseError> {
        if self.peek_op(&[op]).is_some() {
            self.bump();
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn script(&mut self) -> Parsed {
        let node = self.expression()?;
        if self.peek().kind != Kind::Eof {
            return Err(self.error());
        }
        Ok(node)
    }

    fn expression(&mut self) -> Parsed {
        let left = self.or()?;
        if self.peek_op(&["="]).is_some() {
            self.bump();
            let pos = self.peek().pos;
            self.expression()?;
            return Ok(Node::Unsupported(pos));
        }
        Ok(left)
    }

    fn or(&mut self) -> Parsed {
        let mut left = self.and()?;
        while self.peek_op(&["||"]).is_some() {
            self.bump();
            let right = self.and()?;
            left = Node::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self) -> Parsed {
        let mut left = self.bitwise()?;
        while self.peek_op(&["&&"]).is_some() {
            self.bump();
            let right = self.bitwise()?;
            left = Node::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    /// `|`, `^`, `&` (never supported).
    fn bitwise(&mut self) -> Parsed {
        let mut left = self.equality()?;
        while self.peek_op(&["|", "^", "&"]).is_some() {
            self.bump();
            let pos = self.peek().pos;
            self.equality()?;
            left = Node::Unsupported(pos);
        }
        Ok(left)
    }

    fn equality(&mut self) -> Parsed {
        let left = self.relational()?;
        let Some(op) = self.peek_op(&["==", "!="]) else {
            return Ok(left);
        };
        self.bump();
        let pos = self.peek().pos;
        let right = self.relational()?;
        let op = if op == "==" { Cmp::Eq } else { Cmp::Ne };
        Ok(cmp(op, pos, left, right))
    }

    fn relational(&mut self) -> Parsed {
        let left = self.additive()?;
        let Some(op) = self.peek_op(&[">", "<", ">=", "<=", "=~", "!~", "=^", "!^", "=$", "!$"])
        else {
            return Ok(left);
        };
        self.bump();
        let pos = self.peek().pos;
        let right = self.additive()?;
        Ok(match op {
            "=~" => cmp(Cmp::Matches, pos, left, right),
            "=^" => cmp(Cmp::StartsWith, pos, left, right),
            _ => Node::Unsupported(pos),
        })
    }

    fn additive(&mut self) -> Parsed {
        let mut left = self.multiplicative()?;
        while self.peek_op(&["+", "-"]).is_some() {
            self.bump();
            let pos = self.peek().pos;
            self.multiplicative()?;
            left = Node::Unsupported(pos);
        }
        Ok(left)
    }

    fn multiplicative(&mut self) -> Parsed {
        let mut left = self.unary()?;
        while self.peek_op(&["*", "/", "%"]).is_some() {
            self.bump();
            let pos = self.peek().pos;
            self.unary()?;
            left = Node::Unsupported(pos);
        }
        Ok(left)
    }

    fn unary(&mut self) -> Parsed {
        if self.peek_op(&["-", "!", "~"]).is_some() {
            self.bump();
            let pos = self.peek().pos;
            self.unary()?;
            return Ok(Node::Unsupported(pos));
        }
        self.primary()
    }

    fn primary(&mut self) -> Parsed {
        let t = self.peek().clone();
        match t.kind {
            Kind::Op("(") => {
                self.bump();
                let e = self.expression()?;
                self.expect(")")?;
                Ok(e)
            }
            Kind::Str(value) => {
                self.bump();
                Ok(Node::Str(value, t.pos))
            }
            Kind::Literal => {
                self.bump();
                Ok(Node::Unsupported(t.pos))
            }
            Kind::Ident(name) => {
                self.bump();
                let mut suffixed = false;
                loop {
                    if self.peek_op(&["."]).is_some() {
                        self.bump();
                        match self.peek().kind {
                            Kind::Ident(_) => {
                                self.bump();
                            }
                            _ => return Err(self.error()),
                        }
                    } else if self.peek_op(&["("]).is_some() {
                        self.bump();
                        self.arguments()?;
                    } else if self.peek_op(&["["]).is_some() {
                        self.bump();
                        self.expression()?;
                        self.expect("]")?;
                    } else {
                        break;
                    }
                    suffixed = true;
                }
                Ok(if suffixed {
                    Node::Unsupported(t.pos)
                } else {
                    Node::Ident(name, t.pos)
                })
            }
            _ => Err(self.error()),
        }
    }

    /// `(` already read: `expr (, expr)* )` or `)`.
    fn arguments(&mut self) -> Result<(), ParseError> {
        if self.peek_op(&[")"]).is_some() {
            self.bump();
            return Ok(());
        }
        loop {
            self.expression()?;
            if self.peek_op(&[","]).is_some() {
                self.bump();
                continue;
            }
            return self.expect(")");
        }
    }
}

fn cmp(op: Cmp, pos: Pos, left: Node, right: Node) -> Node {
    let regex = match (&op, &right) {
        (Cmp::Matches, Node::Str(pattern, _)) => Some(compile(pattern)),
        _ => None,
    };
    Node::Cmp {
        op,
        pos,
        left: Box::new(left),
        right: Box::new(right),
        regex,
    }
}

/// `pattern` as a full-match regex, or Java's description of its error.
fn compile(pattern: &str) -> Result<Regex, String> {
    Regex::new(&format!("^(?:{pattern})$")).map_err(|e| java_regex_error(pattern, &e.to_string()))
}

/// The `PatternSyntaxException` description Java gives for what the regex
/// crate refused.
fn java_regex_error(pattern: &str, rust: &str) -> String {
    let unclosed_class = rust.contains("unclosed character class");
    if rust.contains("invalid character class range") || (unclosed_class && pattern.ends_with('-'))
    {
        "Illegal character range".into()
    } else if unclosed_class {
        "Unclosed character class".into()
    } else if rust.contains("unclosed group") {
        "Unclosed group".into()
    } else if rust.contains("unopened group") {
        "Unmatched closing ')'".into()
    } else if rust.contains("repetition operator missing expression") {
        "Dangling meta character".into()
    } else if rust.contains("incomplete escape sequence") {
        "Unexpected internal error".into()
    } else {
        "Illegal/unsupported escape sequence".into()
    }
}

// ------------------------------------------------------------------- public

/// A parsed, validated CSEL expression.
#[derive(Debug, Clone)]
pub struct Csel {
    root: Node,
}

impl Csel {
    /// Parses and validates `expr`. The error is the full message Nexus
    /// reports (`Invalid CSEL: ...`).
    pub fn parse(expr: &str) -> Result<Self, String> {
        let toks = lex(expr).map_err(|e| parse_message(&e))?;
        let rendered = render(expr, &toks);
        let root = Parser { toks, at: 0 }
            .script()
            .map_err(|e| parse_message(&e))?;
        validate(&root).map_err(|(text, pos)| {
            format!(
                "Invalid CSEL: {text} in '{rendered}' at line {} column {}",
                pos.line, pos.col
            )
        })?;
        Ok(Self { root })
    }

    /// Whether an asset at `path` (leading `/`) of a repository of `format`
    /// is selected.
    pub fn matches(&self, format: &str, path: &str) -> bool {
        eval(&self.root, format, path)
    }
}

fn parse_message(e: &ParseError) -> String {
    format!(
        "Invalid CSEL: parsing error in '{}' at line {} column {}",
        e.image, e.pos.line, e.pos.col
    )
}

/// `expr` with every string literal re-quoted with single quotes.
fn render(expr: &str, toks: &[Token]) -> String {
    let chars: Vec<char> = expr.chars().collect();
    let mut out = String::with_capacity(expr.len());
    let mut at = 0;
    for t in toks {
        let Kind::Str(value) = &t.kind else { continue };
        out.extend(&chars[at..t.span.0]);
        out.push('\'');
        out.push_str(&value.replace('\'', "\\'"));
        out.push('\'');
        at = t.span.1;
    }
    out.extend(&chars[at..]);
    out
}

fn validate(node: &Node) -> Result<(), (String, Pos)> {
    match node {
        Node::And(l, r) | Node::Or(l, r) => {
            validate(l)?;
            validate(r)
        }
        Node::Cmp {
            pos,
            left,
            right,
            regex,
            ..
        } => {
            if let Some(Err(e)) = regex {
                return Err((e.clone(), *pos));
            }
            validate(left)?;
            validate(right)
        }
        Node::Ident(name, pos) => match name.as_str() {
            "format" | "path" => Ok(()),
            _ => Err((
                format!("Invalid identifier {name}, expected one of {IDENTIFIERS}"),
                *pos,
            )),
        },
        Node::Str(value, pos) => {
            if value.contains(['"', '\'']) {
                Err((
                    format!(
                        "String literal '{value}' should not contain embedded string (\" or ')"
                    ),
                    *pos,
                ))
            } else {
                Ok(())
            }
        }
        Node::Unsupported(pos) => Err((NOT_SUPPORTED.into(), *pos)),
    }
}

fn value<'a>(node: &'a Node, format: &'a str, path: &'a str) -> Option<&'a str> {
    match node {
        Node::Ident(name, _) if name == "format" => Some(format),
        Node::Ident(name, _) if name == "path" => Some(path),
        Node::Str(v, _) => Some(v),
        _ => None,
    }
}

fn eval(node: &Node, format: &str, path: &str) -> bool {
    match node {
        Node::And(l, r) => eval(l, format, path) && eval(r, format, path),
        Node::Or(l, r) => eval(l, format, path) || eval(r, format, path),
        Node::Cmp {
            op,
            left,
            right,
            regex,
            ..
        } => {
            let (Some(l), Some(r)) = (value(left, format, path), value(right, format, path)) else {
                return false;
            };
            match op {
                Cmp::Eq => l == r,
                Cmp::Ne => l != r,
                Cmp::StartsWith => l.starts_with(r),
                Cmp::Matches => match regex {
                    Some(Ok(re)) => re.is_match(l),
                    _ => false,
                },
            }
        }
        _ => false,
    }
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    fn err(expr: &str) -> String {
        Csel::parse(expr).expect_err(expr)
    }

    #[test]
    fn accepted_expressions_evaluate() {
        let c = Csel::parse(r#"format == "raw" and path =^ "/ep/""#).unwrap();
        assert!(c.matches("raw", "/ep/a.txt"));
        assert!(!c.matches("raw", "/other/b.txt"));
        assert!(!c.matches("npm", "/ep/a.txt"));

        let c = Csel::parse(r#"format != "raw""#).unwrap();
        assert!(c.matches("npm", "/x"));
        assert!(!c.matches("raw", "/x"));

        let c = Csel::parse(r#"(format == "raw" or format == "npm") and path =^ "/a""#).unwrap();
        assert!(c.matches("npm", "/a/b"));
        assert!(!c.matches("maven2", "/a/b"));

        let c = Csel::parse(r#"format == "raw" && path == "x""#).unwrap();
        assert!(c.matches("raw", "x"));

        let c = Csel::parse("path == 'single'").unwrap();
        assert!(c.matches("raw", "single"));

        let c = Csel::parse(r#"path =~ "^/a/.*\.txt$""#).unwrap();
        assert!(c.matches("raw", "/a/b/c.txt"));
        assert!(!c.matches("raw", "/a/b/ctxt"));
        // `=~` is a full match
        let c = Csel::parse(r#"path =~ "/ep2/.*""#).unwrap();
        assert!(c.matches("raw", "/ep2/x"));
        assert!(!c.matches("raw", "/x/ep2/x"));

        let c = Csel::parse(r#"format eq "raw" || path ne "/x""#).unwrap();
        assert!(c.matches("npm", "/y"));
        assert!(!c.matches("npm", "/x"));
    }

    #[test]
    fn parsing_errors_name_the_token() {
        assert_eq!(
            err("format === raw"),
            "Invalid CSEL: parsing error in '=' at line 1 column 10"
        );
        assert_eq!(
            err("bad =="),
            "Invalid CSEL: parsing error in '' at line 1 column 6"
        );
        assert_eq!(
            err("(format == \"raw\""),
            "Invalid CSEL: parsing error in '' at line 1 column 16"
        );
    }

    #[test]
    fn identifiers_and_unsupported_nodes() {
        assert_eq!(
            err(r#"foo == "x""#),
            "Invalid CSEL: Invalid identifier foo, expected one of [format, path] in 'foo == 'x'' at line 1 column 1"
        );
        assert_eq!(
            err(r#"coordinate.groupId == "org""#),
            "Invalid CSEL: Expression not supported in CSEL selector in 'coordinate.groupId == 'org'' at line 1 column 1"
        );
        assert_eq!(
            err(r#"format > "raw""#),
            "Invalid CSEL: Expression not supported in CSEL selector in 'format > 'raw'' at line 1 column 10"
        );
        assert_eq!(
            err(r#"!(format == "raw")"#),
            "Invalid CSEL: Expression not supported in CSEL selector in '!(format == 'raw')' at line 1 column 2"
        );
        assert_eq!(
            err("format.length() == 3"),
            "Invalid CSEL: Expression not supported in CSEL selector in 'format.length() == 3' at line 1 column 1"
        );
        assert_eq!(
            err(r#"format = "raw""#),
            "Invalid CSEL: Expression not supported in CSEL selector in 'format = 'raw'' at line 1 column 10"
        );
    }

    #[test]
    fn literals_and_regexes() {
        assert_eq!(
            err(r#"path =~ "[a-""#),
            "Invalid CSEL: Illegal character range in 'path =~ '[a-'' at line 1 column 9"
        );
        assert_eq!(
            err(r#"path == 'a"b'"#),
            r#"Invalid CSEL: String literal 'a"b' should not contain embedded string (" or ') in 'path == 'a"b'' at line 1 column 9"#
        );
        assert_eq!(
            err(r#"path == "a'b""#),
            r#"Invalid CSEL: String literal 'a'b' should not contain embedded string (" or ') in 'path == 'a\'b'' at line 1 column 9"#
        );
    }

    #[test]
    fn java_regex_descriptions() {
        assert_eq!(
            java_regex_error("[ab", "unclosed character class"),
            "Unclosed character class"
        );
        assert_eq!(
            java_regex_error("[b-a]", "invalid character class range"),
            "Illegal character range"
        );
        assert_eq!(java_regex_error("(a", "unclosed group"), "Unclosed group");
    }
}
