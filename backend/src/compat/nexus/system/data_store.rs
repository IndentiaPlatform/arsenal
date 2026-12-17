//! `GET|PUT /beta/data-store` (REQ-NEXUS-SYSTEM-027).
//!
//! Nexus reports the one data store it runs on. The fork runs on the
//! PostgreSQL database of `DATABASE_URL`, reported as a `jdbc` store named
//! `nexus` with the password left out. Switching stores is not supported:
//! a PUT that repeats the current configuration is a 204 no-op, any other
//! change the 400 star Nexus answers for a change it will not apply.

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};
use crate::compat::nexus::json::{NexusJson, Violations};

pub const DATA_STORE: &str = "/service/rest/beta/data-store";

const PUT_PREFIX: &str = "DataStoreApiUpdateXO.updateDataStore.arg0";
const REFUSED: &str = "HTTP 400 Bad Request";

pub fn routes() -> Router<SharedState> {
    Router::new().route(DATA_STORE, get(get_store).put(put_store))
}

/// `DataStoreApiXO` (the GET answer; never carries a password).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct DataStoreXo {
    source: String,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    jdbc_url: String,
    username: Option<String>,
    schema: Option<String>,
    advanced: Option<String>,
}

/// `DataStoreApiUpdateXO`. `password` is accepted and ignored.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataStoreUpdate {
    source: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    name: Option<String>,
    jdbc_url: Option<String>,
    username: Option<String>,
    schema: Option<String>,
    advanced: Option<String>,
}

/// The fork's database as a Nexus data store: `postgres://u:p@h:5432/db?x=y`
/// becomes `jdbc:postgresql://h:5432/db?x=y` with username `u`; credentials
/// in the query (`password=`) are dropped.
fn describe(database_url: &str, max_connections: u32) -> DataStoreXo {
    let (jdbc_url, username) = match url::Url::parse(database_url) {
        Ok(u) => {
            let mut s = format!("jdbc:postgresql://{}", u.host_str().unwrap_or("localhost"));
            if let Some(p) = u.port() {
                s.push_str(&format!(":{p}"));
            }
            s.push_str(u.path());
            let query: Vec<String> = u
                .query_pairs()
                .filter(|(k, _)| !k.eq_ignore_ascii_case("password"))
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            if !query.is_empty() {
                s.push('?');
                s.push_str(&query.join("&"));
            }
            let user = (!u.username().is_empty())
                .then(|| urlencoding::decode(u.username()).map(|c| c.into_owned()))
                .and_then(Result::ok);
            (s, user)
        }
        Err(_) => ("jdbc:postgresql://localhost/".to_string(), None),
    };
    DataStoreXo {
        source: "local".into(),
        kind: "jdbc".into(),
        name: "nexus".into(),
        jdbc_url,
        username,
        schema: Some("public".into()),
        advanced: Some(format!("maximumPoolSize={max_connections}")),
    }
}

fn current(state: &SharedState) -> DataStoreXo {
    describe(
        &state.config.database_url,
        state.config.database_max_connections,
    )
}

/// Bean validation first, then: only the current configuration is accepted.
fn check_update(cur: &DataStoreXo, input: &DataStoreUpdate) -> NexusResult<()> {
    let mut v = Violations::new(PUT_PREFIX);
    v.not_empty("source", input.source.as_deref())
        .not_empty("jdbcUrl", input.jdbc_url.as_deref())
        .not_empty("name", input.name.as_deref())
        .not_empty("type", input.kind.as_deref());
    v.finish()?;
    let same = input.source.as_deref() == Some(cur.source.as_str())
        && input.kind.as_deref() == Some(cur.kind.as_str())
        && input.name.as_deref() == Some(cur.name.as_str())
        && input.jdbc_url.as_deref() == Some(cur.jdbc_url.as_str())
        && (input.username.is_none() || input.username == cur.username)
        && (input.schema.is_none() || input.schema == cur.schema)
        && (input.advanced.is_none() || input.advanced == cur.advanced);
    if same {
        Ok(())
    } else {
        Err(NexusError::star(StatusCode::BAD_REQUEST, REFUSED))
    }
}

async fn get_store(State(state): State<SharedState>) -> Json<DataStoreXo> {
    Json(current(&state))
}

async fn put_store(
    State(state): State<SharedState>,
    NexusJson(input): NexusJson<DataStoreUpdate>,
) -> NexusResult<Response> {
    check_update(&current(&state), &input)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cur() -> DataStoreXo {
        describe(
            "postgresql://registry:s3cret@db.local:5432/artifact_registry?sslmode=require&password=x",
            50,
        )
    }

    fn same_as(c: &DataStoreXo) -> DataStoreUpdate {
        DataStoreUpdate {
            source: Some(c.source.clone()),
            kind: Some(c.kind.clone()),
            name: Some(c.name.clone()),
            jdbc_url: Some(c.jdbc_url.clone()),
            username: c.username.clone(),
            schema: c.schema.clone(),
            advanced: c.advanced.clone(),
        }
    }

    #[test]
    fn describes_without_password() {
        let c = cur();
        assert_eq!(
            c.jdbc_url,
            "jdbc:postgresql://db.local:5432/artifact_registry?sslmode=require"
        );
        assert_eq!(c.username.as_deref(), Some("registry"));
        let body = serde_json::to_value(&c).unwrap();
        assert!(!body.to_string().contains("s3cret"));
        let mut keys: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["advanced", "jdbcUrl", "name", "schema", "source", "type", "username"]
        );
        assert_eq!(body["type"], "jdbc");
        assert_eq!(body["source"], "local");
        assert_eq!(body["name"], "nexus");
    }

    #[test]
    fn unparsable_url_still_reports_jdbc() {
        let c = describe("not a url", 10);
        assert!(c.jdbc_url.starts_with("jdbc:"));
        assert_eq!(c.username, None);
    }

    #[test]
    fn empty_update_lists_four_violations() {
        let e = check_update(&cur(), &DataStoreUpdate::default()).unwrap_err();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        let text = format!("{e:?}");
        for f in ["source", "jdbcUrl", "name", "type"] {
            assert!(text.contains(&format!("{PUT_PREFIX}.{f}")), "{f}: {text}");
        }
    }

    #[test]
    fn unchanged_is_accepted_and_changes_refused() {
        let c = cur();
        assert!(check_update(&c, &same_as(&c)).is_ok());
        let mut minimal = same_as(&c);
        minimal.username = None;
        minimal.schema = None;
        minimal.advanced = None;
        assert!(check_update(&c, &minimal).is_ok());
        let mut other = same_as(&c);
        other.jdbc_url = Some("jdbc:h2:file:/tmp/other".into());
        assert_eq!(
            check_update(&c, &other).unwrap_err(),
            NexusError::star(StatusCode::BAD_REQUEST, REFUSED)
        );
    }

    #[test]
    fn both_methods_have_authz_rows() {
        use crate::compat::nexus::authz::ENDPOINTS;
        for (m, p) in [
            ("GET", "nexus:datastores:read"),
            ("PUT", "nexus:datastores:update"),
        ] {
            let row = ENDPOINTS
                .iter()
                .find(|e| e.method == m && e.pattern == DATA_STORE)
                .expect("authz row");
            assert_eq!(row.permission, Some(p));
        }
    }
}
