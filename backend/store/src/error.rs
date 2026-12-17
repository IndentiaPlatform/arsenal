use std::borrow::Cow;
pub type Result<T, E = Error> = std::result::Result<T, E>;
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct Fault {
    pub state: &'static str,
    pub message: String,
    pub constraint: Option<String>,
}
impl Fault {
    pub fn code(&self) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(self.state))
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn table(&self) -> Option<&str> {
        self.message
            .split_once(": ")?
            .1
            .split_once(".")
            .map(|(table, _)| table)
    }
    pub fn constraint(&self) -> Option<&str> {
        self.constraint.as_deref()
    }
    pub fn is_unique_violation(&self) -> bool {
        self.state == "23505"
    }
    pub fn is_foreign_key_violation(&self) -> bool {
        self.state == "23503"
    }
}
type BoxErr = Box<dyn std::error::Error + Send + Sync>;
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("error returned from database: {0}")]
    Database(Box<Fault>),
    #[error("no rows returned by a query that expected to return at least one row")]
    RowNotFound,
    #[error("pool timed out while waiting for an open connection")]
    PoolTimedOut,
    #[error("attempted to acquire a connection on a closed pool")]
    PoolClosed,
    #[error("error communicating with database: {0}")]
    Io(#[from] std::io::Error),
    #[error("error occurred while attempting to establish a TLS connection: {0}")]
    Tls(BoxErr),
    #[error("store worker crashed")]
    WorkerCrashed,
    #[error("configuration failure: {0}")]
    Configuration(BoxErr),
    #[error("transaction rejected")]
    BeginFailed,
    #[error("invalid savepoint")]
    InvalidSavePointStatement,
    #[error("type named {type_name} not found")]
    TypeNotFound { type_name: String },
    #[error("{0}")]
    AnyDriverError(BoxErr),
    #[error("store protocol: {0}")]
    Protocol(String),
}
impl Error {
    pub fn as_database_error(&self) -> Option<&Fault> {
        if let Self::Database(d) = self {
            Some(d)
        } else {
            None
        }
    }
    pub fn invalid(s: &str) -> Self {
        Self::Protocol(format!("invalid or missing {s}"))
    }
    pub(crate) fn fault(state: &'static str, message: &str) -> Self {
        Self::Database(Box::new(Fault {
            state,
            message: message.to_owned(),
            constraint: None,
        }))
    }
}
// SQLite identifies a violated UNIQUE constraint by its ordered column
// list. Restore the declared name so handlers can distinguish conflicts
// on different keys of the same table.
fn constraint_name(detail: &str) -> Option<String> {
    if let Some(name) = detail.strip_prefix("CHECK constraint failed: ") {
        return Some(name.to_string());
    }
    let columns = detail.strip_prefix("UNIQUE constraint failed: ")?;
    if let Some(name) = columns
        .strip_prefix("index '")
        .and_then(|s| s.strip_suffix('\''))
    {
        return Some(name.to_string());
    }
    static KEYS: std::sync::LazyLock<std::collections::HashMap<String, &str>> =
        std::sync::LazyLock::new(|| {
            let mut keys = std::collections::HashMap::new();
            let mut table = "";
            for line in include_str!("schema.sql").lines().map(str::trim) {
                if let Some(name) = line.strip_prefix("CREATE TABLE \"") {
                    table = name.split('"').next().unwrap_or_default();
                }
                let Some((name, def)) = line
                    .strip_prefix("CONSTRAINT \"")
                    .and_then(|s| s.split_once("\" "))
                else {
                    continue;
                };
                let Some(cols) = def
                    .strip_prefix("UNIQUE (")
                    .or_else(|| def.strip_prefix("PRIMARY KEY ("))
                else {
                    continue;
                };
                let Some((fields, _)) = cols.split_once(')') else {
                    continue;
                };
                let key = fields
                    .split(',')
                    .map(|col| format!("{table}.{}", col.trim().trim_matches('"')))
                    .collect::<Vec<_>>()
                    .join(", ");
                keys.insert(key, name);
            }
            keys
        });
    KEYS.get(columns).map(|name| name.to_string())
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        let state = match e.sqlite_error().map(|x| x.extended_code) {
            Some(1555 | 2067) => "23505",
            Some(787) => "23503",
            Some(1299) => "23502",
            Some(275) => "23514",
            _ => "HY000",
        };
        let detail = match &e {
            rusqlite::Error::SqliteFailure(_, Some(msg)) => msg.clone(),
            rusqlite::Error::SqlInputError { msg, .. } => msg.clone(),
            _ => e.to_string(),
        };
        Self::Database(Box::new(Fault {
            state,
            constraint: constraint_name(&detail),
            message: detail,
        }))
    }
}
