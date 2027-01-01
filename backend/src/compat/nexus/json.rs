//! JSON request bodies of the Nexus REST API.
//!
//! Nexus parses bodies with Jackson and reports problems in fixed texts that
//! clients and the conformance suite match exactly:
//!
//! - malformed JSON → `{"id":"*","message":"Could not process the input: <Jackson parser text>"}`;
//! - a value that does not fit its type (an enum constant, a constructor
//!   that refuses its input) → a validation array with **one entry per JSON
//!   level** of the failing value (`raw` + `contentDisposition`, `actions` +
//!   `*` for an array element), each carrying the same Jackson text;
//! - bean validation (`must not be null`, ...) → a validation array whose ids
//!   are `<Model>.<op>.arg0.<field>`, every violation reported together,
//!   before any business rule runs ([`Violations`]).
//!
//! [`NexusJson`] does the first two; enums declared with [`nexus_enum!`]
//! produce the Jackson enum text, and [`construct_error`] the
//! `Cannot construct instance of ...` one.

use axum::{
    body::Bytes,
    extract::{FromRequest, Request},
    http::StatusCode,
};
use serde::de::DeserializeOwned;

use super::error::{NexusError, NexusResult, ValidationEntry};

/// What Jackson says it expected when it meets a token that is not a value.
const EXPECTING_VALUE: &str =
    "(JSON String, Number, Array, Object or token 'null', 'true' or 'false')";

/// A JSON enum with its Java class name and accepted constants, so a bad
/// value is reported in Jackson's words.
pub trait NexusEnum: Sized + 'static {
    /// Fully qualified Java class (`org.sonatype.nexus.repository.raw.ContentDisposition`).
    const JAVA_CLASS: &'static str;
    /// The constants in the order Nexus lists them.
    const VALUES: &'static [&'static str];

    fn from_constant(value: &str) -> Option<Self>;
    fn as_constant(&self) -> &'static str;

    /// `Cannot deserialize value of type `<class>` from String "<v>": not one
    /// of the values accepted for Enum class: [A, B]`.
    fn rejection(value: &str) -> String {
        enum_error(Self::JAVA_CLASS, Self::VALUES, value)
    }
}

/// Jackson's text for a string that is not one of an enum's constants.
pub fn enum_error(java_class: &str, values: &[&str], value: &str) -> String {
    format!(
        "Cannot deserialize value of type `{java_class}` from String {}: not one of the values accepted for Enum class: [{}]",
        serde_json::to_string(value).unwrap_or_default(),
        values.join(", ")
    )
}

/// Jackson's text for a model constructor that refused its input
/// (`Cannot construct instance of `<class>`, problem: <problem>`); raise it
/// from a `TryFrom` / custom `Deserialize` so it lands on that object's path.
pub fn construct_error(java_class: &str, problem: &str) -> String {
    format!("Cannot construct instance of `{java_class}`, problem: {problem}")
}

/// Declares a Nexus JSON enum: (de)serialises as its constants and rejects
/// anything else with [`NexusEnum::rejection`].
///
/// ```ignore
/// nexus_enum! {
///     pub enum ContentDisposition: "org.sonatype.nexus.repository.raw.ContentDisposition" {
///         Inline = "INLINE",
///         Attachment = "ATTACHMENT",
///     }
/// }
/// ```
#[macro_export]
macro_rules! nexus_enum {
    ($(#[$meta:meta])* $vis:vis enum $name:ident : $class:literal { $($variant:ident = $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        $vis enum $name { $($variant),+ }

        impl $crate::compat::nexus::json::NexusEnum for $name {
            const JAVA_CLASS: &'static str = $class;
            const VALUES: &'static [&'static str] = &[$($value),+];
            fn from_constant(value: &str) -> Option<Self> {
                match value { $($value => Some(Self::$variant),)+ _ => None }
            }
            fn as_constant(&self) -> &'static str {
                match self { $(Self::$variant => $value),+ }
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str($crate::compat::nexus::json::NexusEnum::as_constant(self))
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                use $crate::compat::nexus::json::NexusEnum;
                let value = <String as ::serde::Deserialize>::deserialize(d)?;
                Self::from_constant(&value)
                    .ok_or_else(|| <D::Error as ::serde::de::Error>::custom(Self::rejection(&value)))
            }
        }
    };
}

/// A Nexus JSON body: `NexusJson(model)`. Rejections are already in the
/// Nexus shapes (see the module docs).
#[derive(Debug, Clone)]
pub struct NexusJson<T>(pub T);

impl<T, S> FromRequest<S> for NexusJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = NexusError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|rejection| NexusError::siesta(rejection.status()))?;
        parse(&bytes).map(NexusJson)
    }
}

/// Parses a body the way Nexus does (see the module docs).
pub fn parse<T: DeserializeOwned>(body: &[u8]) -> NexusResult<T> {
    let value: serde_json::Value = serde_json::from_slice(body)
        .map_err(|err| not_processable(&jackson_syntax_text(body, &err)))?;
    serde_path_to_error::deserialize(value).map_err(|err| {
        let path = path_ids(err.path());
        let message = err.inner().to_string();
        if path.is_empty() {
            not_processable(&message)
        } else {
            NexusError::validation_entries(
                path.into_iter()
                    .map(|id| ValidationEntry::new(id, message.clone()))
                    .collect(),
            )
        }
    })
}

fn not_processable(text: &str) -> NexusError {
    NexusError::star_raw(
        StatusCode::BAD_REQUEST,
        format!("Could not process the input: {text}"),
    )
}

/// One id per JSON level of `path`: the field name for an object member,
/// `*` for an array element.
fn path_ids(path: &serde_path_to_error::Path) -> Vec<String> {
    use serde_path_to_error::Segment;
    path.iter()
        .filter_map(|segment| match segment {
            Segment::Map { key } => Some(key.clone()),
            Segment::Seq { .. } => Some("*".to_string()),
            Segment::Enum { variant } => Some(variant.clone()),
            Segment::Unknown => None,
        })
        .collect()
}

/// A Java identifier character, the set Jackson collects an unrecognised
/// token from.
fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Jackson's parser text for a body serde_json refused.
fn jackson_syntax_text(body: &[u8], err: &serde_json::Error) -> String {
    if body.iter().all(u8::is_ascii_whitespace) {
        return "No content to map due to end-of-input".to_string();
    }
    if err.is_eof() {
        // A bareword cut off by the end of the body (`tru`) is still an
        // unrecognised token to Jackson, not a premature end.
        return trailing_bareword(body).map_or_else(
            || "Unexpected end-of-input".to_string(),
            |token| format!("Unrecognized token '{token}': was expecting {EXPECTING_VALUE}"),
        );
    }
    let Some(at) = byte_offset(body, err.line(), err.column()) else {
        return format!("Unexpected character: expected a valid value {EXPECTING_VALUE}");
    };
    let at = at.min(body.len() - 1);
    if is_token_byte(body[at]) {
        let start = body[..at]
            .iter()
            .rposition(|b| !is_token_byte(*b))
            .map_or(0, |p| p + 1);
        let end = body[at..]
            .iter()
            .position(|b| !is_token_byte(*b))
            .map_or(body.len(), |p| at + p);
        let token = String::from_utf8_lossy(&body[start..end]);
        return format!("Unrecognized token '{token}': was expecting {EXPECTING_VALUE}");
    }
    let c = body[at] as char;
    format!(
        "Unexpected character ('{c}' (code {})): expected a valid value {EXPECTING_VALUE}",
        body[at]
    )
}

/// The run of identifier bytes the body ends with (trailing whitespace
/// ignored), when it is a bareword: starts with a letter and is not the tail
/// of a string or a number.
fn trailing_bareword(body: &[u8]) -> Option<String> {
    let end = body.iter().rposition(|b| !b.is_ascii_whitespace())? + 1;
    let start = body[..end]
        .iter()
        .rposition(|b| !is_token_byte(*b))
        .map_or(0, |p| p + 1);
    let preceded_by_quote = start > 0 && body[start - 1] == b'"';
    (start < end && body[start].is_ascii_alphabetic() && !preceded_by_quote)
        .then(|| String::from_utf8_lossy(&body[start..end]).into_owned())
}

/// The byte offset of serde_json's 1-based `line`/`column` (the column is
/// the last byte it read, i.e. the offending one).
fn byte_offset(body: &[u8], line: usize, column: usize) -> Option<usize> {
    if line == 0 || column == 0 {
        return None;
    }
    let line_start = if line == 1 {
        0
    } else {
        body.iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .nth(line - 2)
            .map(|(i, _)| i + 1)?
    };
    Some(line_start + column - 1)
}

/// Bean-validation violations of one request model, collected so every
/// violation is reported together.
#[derive(Debug, Default)]
pub struct Violations {
    prefix: String,
    entries: Vec<ValidationEntry>,
}

impl Violations {
    /// `prefix` is the `<Model>.<op>.arg0` part of the ids (empty for the
    /// endpoints that report bare field names).
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            entries: Vec::new(),
        }
    }

    fn id(&self, field: &str) -> String {
        match (self.prefix.is_empty(), field.is_empty()) {
            (true, _) => field.to_string(),
            (false, true) => self.prefix.clone(),
            (false, false) => format!("{}.{field}", self.prefix),
        }
    }

    /// Adds a violation on `field` (a dotted path below the prefix).
    pub fn add(&mut self, field: &str, message: impl Into<String>) -> &mut Self {
        let id = self.id(field);
        self.entries.push(ValidationEntry::new(id, message));
        self
    }

    /// `@NotNull`.
    pub fn not_null<V>(&mut self, field: &str, value: &Option<V>) -> &mut Self {
        if value.is_none() {
            self.add(field, "must not be null");
        }
        self
    }

    /// `@NotEmpty` / `@NotBlank` on a string (missing or empty).
    pub fn not_empty(&mut self, field: &str, value: Option<&str>) -> &mut Self {
        if value.is_none_or(str::is_empty) {
            self.add(field, "must not be empty");
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `Ok` when nothing was violated, else the 400 validation array.
    pub fn finish(self) -> NexusResult<()> {
        if self.entries.is_empty() {
            Ok(())
        } else {
            Err(NexusError::validation_entries(self.entries))
        }
    }
}

/// Jackson's `DefaultPrettyPrinter`, which Nexus's REST layer renders every
/// JSON response with: objects one member per line (`"k" : v`, two spaces
/// per object level), arrays inline (`[ a, b ]`), empty containers `[ ]` and
/// `{ }`. Clients and the conformance suite compare empty results
/// byte-for-byte, so listings go through [`pretty`].
#[derive(Debug, Default)]
struct JacksonFormatter {
    /// Object nesting (arrays are inline and do not indent).
    objects: usize,
    /// Per open container: whether it has a member yet.
    filled: Vec<bool>,
}

impl JacksonFormatter {
    fn indent<W: ?Sized + std::io::Write>(&self, w: &mut W) -> std::io::Result<()> {
        w.write_all(b"\n")?;
        for _ in 0..self.objects {
            w.write_all(b"  ")?;
        }
        Ok(())
    }
}

impl serde_json::ser::Formatter for JacksonFormatter {
    fn begin_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.filled.push(false);
        w.write_all(b"[")
    }

    fn end_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.filled.pop();
        w.write_all(b" ]")
    }

    fn begin_array_value<W: ?Sized + std::io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if let Some(f) = self.filled.last_mut() {
            *f = true;
        }
        w.write_all(if first { b" " } else { b", " })
    }

    fn begin_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.objects += 1;
        self.filled.push(false);
        w.write_all(b"{")
    }

    fn end_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.objects -= 1;
        if self.filled.pop().unwrap_or(false) {
            self.indent(w)?;
            w.write_all(b"}")
        } else {
            w.write_all(b" }")
        }
    }

    fn begin_object_key<W: ?Sized + std::io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if let Some(f) = self.filled.last_mut() {
            *f = true;
        }
        if !first {
            w.write_all(b",")?;
        }
        self.indent(w)
    }

    fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        w.write_all(b" : ")
    }
}

/// `value` rendered the way Jackson's default pretty printer does.
pub fn to_pretty_string<T: serde::Serialize + ?Sized>(value: &T) -> String {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, JacksonFormatter::default());
    if value.serialize(&mut ser).is_err() {
        return String::new();
    }
    String::from_utf8(out).unwrap_or_default()
}

/// `200 application/json` with the Jackson pretty-printed body.
pub fn pretty<T: serde::Serialize + ?Sized>(value: &T) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        to_pretty_string(value),
    )
        .into_response()
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[test]
    fn pretty_printing_matches_jackson() {
        let empty: Vec<u8> = Vec::new();
        assert_eq!(to_pretty_string(&empty), "[ ]");
        assert_eq!(to_pretty_string(&serde_json::json!({})), "{ }");
        assert_eq!(
            to_pretty_string(&serde_json::json!([1, "a"])),
            "[ 1, \"a\" ]"
        );
        assert_eq!(
            to_pretty_string(&serde_json::json!([{"a": 1, "b": {"c": [], "d": {}}}])),
            "[ {\n  \"a\" : 1,\n  \"b\" : {\n    \"c\" : [ ],\n    \"d\" : { }\n  }\n} ]"
        );
    }

    crate::nexus_enum! {
        enum Disposition: "org.sonatype.nexus.repository.raw.ContentDisposition" {
            Inline = "INLINE",
            Attachment = "ATTACHMENT",
        }
    }

    crate::nexus_enum! {
        enum Action: "org.sonatype.nexus.security.privilege.rest.PrivilegeAction" {
            Read = "READ",
            Browse = "BROWSE",
        }
    }

    #[derive(Debug, Deserialize)]
    struct Raw {
        #[serde(rename = "contentDisposition")]
        content_disposition: Option<Disposition>,
    }

    #[derive(Debug, Deserialize)]
    struct Repo {
        name: Option<String>,
        raw: Option<Raw>,
        actions: Option<Vec<Action>>,
        storage: Option<Storage>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(try_from = "StorageIn")]
    struct Storage {
        write_policy: String,
    }

    #[derive(Debug, Deserialize)]
    struct StorageIn {
        #[serde(rename = "writePolicy")]
        write_policy: Option<String>,
    }

    impl TryFrom<StorageIn> for Storage {
        type Error = String;
        fn try_from(v: StorageIn) -> Result<Self, String> {
            const CLASS: &str =
                "org.sonatype.nexus.repository.rest.api.model.HostedStorageAttributes";
            match v.write_policy.as_deref() {
                None => Err(construct_error(CLASS, "writePolicy is required")),
                Some(p @ ("ALLOW" | "ALLOW_ONCE" | "DENY")) => Ok(Storage {
                    write_policy: p.to_string(),
                }),
                Some(p) => Err(construct_error(
                    CLASS,
                    &format!("Invalid writePolicy: '{p}'. Valid values: ALLOW, ALLOW_ONCE, DENY"),
                )),
            }
        }
    }

    fn err_of<T: DeserializeOwned + std::fmt::Debug>(body: &str) -> NexusError {
        parse::<T>(body.as_bytes()).unwrap_err()
    }

    fn star_raw(msg: &str) -> NexusError {
        NexusError::star_raw(StatusCode::BAD_REQUEST, msg)
    }

    #[test]
    fn malformed_json_is_jackson_unrecognized_token() {
        for (body, token) in [
            ("notjson", "notjson"),
            ("not json", "not"),
            ("{\"a\": nope}", "nope"),
            ("  \n tru", "tru"),
        ] {
            let expected = format!(
                "Could not process the input: Unrecognized token '{token}': was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')"
            );
            assert_eq!(err_of::<Repo>(body), star_raw(&expected), "{body:?}");
        }
    }

    #[test]
    fn other_syntax_errors() {
        assert_eq!(
            err_of::<Repo>(""),
            star_raw("Could not process the input: No content to map due to end-of-input")
        );
        for truncated in ["{\"name\":", "{\"name\":\"ab", "[1, 2"] {
            assert_eq!(
                err_of::<Repo>(truncated),
                star_raw("Could not process the input: Unexpected end-of-input"),
                "{truncated:?}"
            );
        }
        assert_eq!(
            err_of::<Repo>("{\"name\":"),
            star_raw("Could not process the input: Unexpected end-of-input")
        );
        assert_eq!(
            err_of::<Repo>("{\"name\": #}"),
            star_raw("Could not process the input: Unexpected character ('#' (code 35)): expected a valid value (JSON String, Number, Array, Object or token 'null', 'true' or 'false')")
        );
    }

    #[test]
    fn enum_error_lands_on_every_json_level() {
        let msg = "Cannot deserialize value of type `org.sonatype.nexus.repository.raw.ContentDisposition` from String \"SIDEWAYS\": not one of the values accepted for Enum class: [INLINE, ATTACHMENT]";
        assert_eq!(
            err_of::<Repo>(r#"{"raw":{"contentDisposition":"SIDEWAYS"}}"#),
            NexusError::validation([("raw", msg), ("contentDisposition", msg)])
        );
        let msg = "Cannot deserialize value of type `org.sonatype.nexus.security.privilege.rest.PrivilegeAction` from String \"CREATE\": not one of the values accepted for Enum class: [READ, BROWSE]";
        assert_eq!(
            err_of::<Repo>(r#"{"actions":["READ","CREATE"]}"#),
            NexusError::validation([("actions", msg), ("*", msg)])
        );
    }

    #[test]
    fn construct_error_lands_on_the_object() {
        assert_eq!(
            err_of::<Repo>(r#"{"storage":{"writePolicy":"sometimes"}}"#),
            NexusError::validation([(
                "storage",
                "Cannot construct instance of `org.sonatype.nexus.repository.rest.api.model.HostedStorageAttributes`, problem: Invalid writePolicy: 'sometimes'. Valid values: ALLOW, ALLOW_ONCE, DENY"
            )])
        );
        assert_eq!(
            err_of::<Repo>(r#"{"storage":{}}"#),
            NexusError::validation([(
                "storage",
                "Cannot construct instance of `org.sonatype.nexus.repository.rest.api.model.HostedStorageAttributes`, problem: writePolicy is required"
            )])
        );
    }

    #[test]
    fn a_top_level_type_mismatch_is_not_processable() {
        assert_eq!(
            err_of::<Repo>("\"x\""),
            star_raw(
                "Could not process the input: invalid type: string \"x\", expected struct Repo"
            )
        );
    }

    #[test]
    fn valid_bodies_parse_and_enums_round_trip() {
        let repo: Repo = parse(br#"{"name":"r","raw":{"contentDisposition":"INLINE"},"actions":["BROWSE"],"storage":{"writePolicy":"DENY"}}"#).unwrap();
        assert_eq!(repo.name.as_deref(), Some("r"));
        assert_eq!(
            repo.raw.unwrap().content_disposition,
            Some(Disposition::Inline)
        );
        assert_eq!(repo.actions.unwrap(), [Action::Browse]);
        assert_eq!(repo.storage.unwrap().write_policy, "DENY");
        assert_eq!(
            serde_json::to_string(&Disposition::Attachment).unwrap(),
            "\"ATTACHMENT\""
        );
        assert_eq!(Action::from_constant("READ"), Some(Action::Read));
        assert_eq!(Action::from_constant("read"), None);
        assert_eq!(Disposition::VALUES, ["INLINE", "ATTACHMENT"]);
    }

    #[test]
    fn violations_collect_every_field_under_the_prefix() {
        let mut v = Violations::new("ApiCreateUser.createUser.arg0");
        v.not_empty("userId", None)
            .not_empty("firstName", Some(""))
            .not_empty("lastName", Some("x"))
            .not_null::<bool>("status", &None)
            .not_null("roles", &Some(1))
            .add("emailAddress", "must be a well-formed email address");
        assert_eq!(
            v.finish().unwrap_err(),
            NexusError::validation([
                ("ApiCreateUser.createUser.arg0.userId", "must not be empty"),
                (
                    "ApiCreateUser.createUser.arg0.firstName",
                    "must not be empty"
                ),
                ("ApiCreateUser.createUser.arg0.status", "must not be null"),
                (
                    "ApiCreateUser.createUser.arg0.emailAddress",
                    "must be a well-formed email address"
                ),
            ])
        );

        let mut bare = Violations::new("");
        bare.not_null::<u8>("name", &None);
        assert_eq!(
            bare.finish().unwrap_err(),
            NexusError::validation([("name", "must not be null")])
        );

        let mut arg = Violations::new("X.op.arg0");
        arg.add("", "must not be null");
        assert!(!arg.is_empty());
        assert_eq!(
            arg.finish().unwrap_err(),
            NexusError::validation([("X.op.arg0", "must not be null")])
        );
        assert!(Violations::new("p").finish().is_ok());
    }

    #[tokio::test]
    async fn extractor_parses_and_rejects() {
        use axum::body::Body;
        let req = Request::builder()
            .method("POST")
            .uri("/")
            .body(Body::from(r#"{"name":"x"}"#))
            .unwrap();
        let NexusJson(repo) = NexusJson::<Repo>::from_request(req, &()).await.unwrap();
        assert_eq!(repo.name.as_deref(), Some("x"));

        let req = Request::builder()
            .method("POST")
            .uri("/")
            .body(Body::from("notjson"))
            .unwrap();
        let err = NexusJson::<Repo>::from_request(req, &()).await.unwrap_err();
        assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    }
}
