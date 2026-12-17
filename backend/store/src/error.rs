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
        Self::fault(state, &detail)
    }
}
