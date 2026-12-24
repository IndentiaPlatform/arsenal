//! Browser sessions use a random opaque identifier, scoped to one account
//! version. Only its digest reaches IndentiaDB. Key rotation and grant
//! edits invalidate every prior session, including across server restarts.
use super::{
    check_key,
    db::{digest, literal, sha, ApiResult, Db},
    json, Code, Extension, HeaderMap, Identity, Json, State, Value,
};
use axum::{
    http::header::SET_COOKIE,
    response::{IntoResponse, Response},
};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

const COOKIE: &str = "__Host-arsenal-session";
const SESSION_HINT: &str = "ak_session";
const LIFE: i64 = 900;
const MAX_LIFE: i64 = 28800;

pub(super) fn same_origin(headers: &HeaderMap) -> ApiResult<()> {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|s| s != "same-origin" && s != "none")
    {
        return Err(Code::FORBIDDEN);
    }
    if let Some(origin) = headers.get("origin") {
        let host = headers
            .get("host")
            .and_then(|v| v.to_str().ok())
            .ok_or(Code::FORBIDDEN)?;
        if origin.to_str().ok() != Some(&format!("https://{host}")) {
            return Err(Code::FORBIDDEN);
        }
    }
    Ok(())
}
fn cookie(headers: &HeaderMap) -> ApiResult<String> {
    same_origin(headers)?;
    let value = headers
        .get("cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.split(';')
                .filter_map(|pair| pair.trim().split_once('='))
                .find(|(k, _)| *k == COOKIE)
        })
        .map(|(_, value)| value)
        .filter(|v| digest(v))
        .ok_or(Code::UNAUTHORIZED)?;
    Ok(sha(value))
}
fn response(token: &str, ttl: i64) -> Response {
    let value =
        format!("{COOKIE}={token}; Max-Age={ttl}; Path=/; Secure; HttpOnly; SameSite=Strict");
    // The UI uses this credential-free marker to decide whether to call /auth/me.
    let hint_value = if ttl > 0 { "1" } else { "" };
    let hint =
        format!("{SESSION_HINT}={hint_value}; Max-Age={ttl}; Path=/; Secure; SameSite=Strict");
    let mut response = (
        [(SET_COOKIE, value)],
        Json(json!({
            "access_token": "",
            "refresh_token": "",
            "token_type": "cookie",
            "expires_in": ttl,
            "must_change_password": false,
        })),
    )
        .into_response();
    response
        .headers_mut()
        .append(SET_COOKIE, hint.parse().expect("valid session hint cookie"));
    response
}
async fn issue(db: &Db, user: &Identity, until: i64) -> ApiResult<Response> {
    let now = Utc::now().timestamp();
    let ttl = LIFE.min(until - now);
    if ttl <= 0 {
        return Err(Code::UNAUTHORIZED);
    }
    let raw = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let id = sha(&raw);
    let g = format!("{}sessions", db.ns);
    let value =
        literal(&json!({"name":user.name,"version":user.version,"until":until}).to_string());
    let expires = now + ttl;
    let q = format!(
        "INSERT DATA {{ GRAPH <{g}> {{ <{g}/{id}> a:session {value} ; a:expires {expires} }} }}"
    );
    let result = db.post("update", &q).await?;
    if result["success"] != true || result["affected_triples"] != 2 {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    Ok(response(&raw, ttl))
}
async fn remove(db: &Db, id: &str) -> ApiResult<()> {
    let g = format!("{}sessions", db.ns);
    let block = format!("GRAPH <{g}> {{ <{g}/{id}> a:session ?s ; a:expires ?e }}");
    let result = db
        .post(
            "update",
            &format!("DELETE {{ {block} }} WHERE {{ {block} }}"),
        )
        .await?;
    if result["success"] != true || result["affected_triples"] != 2 {
        return Err(Code::UNAUTHORIZED);
    }
    Ok(())
}
async fn load(db: &Db, id: &str) -> ApiResult<(Identity, i64)> {
    let g = format!("{}sessions", db.ns);
    let q = format!(
        "SELECT ?s ?e WHERE {{ GRAPH <{g}> {{ <{g}/{id}> a:session ?s ; a:expires ?e }} }} LIMIT 2"
    );
    let rows = db.select(&q).await?;
    let [hit] = rows.as_slice() else {
        return Err(Code::UNAUTHORIZED);
    };
    let expiry = hit
        .get("e")
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or(Code::UNAUTHORIZED)?;
    let row: Value = serde_json::from_str(hit.get("s").ok_or(Code::UNAUTHORIZED)?)
        .map_err(|_| Code::UNAUTHORIZED)?;
    let name = row["name"].as_str().ok_or(Code::UNAUTHORIZED)?;
    let until = row["until"].as_i64().ok_or(Code::UNAUTHORIZED)?;
    let now = Utc::now().timestamp();
    if expiry.min(until) <= now {
        return Err(Code::UNAUTHORIZED);
    }
    let rec = db.read("accounts", name).await?.ok_or(Code::UNAUTHORIZED)?;
    if rec["version"] != row["version"] {
        return Err(Code::UNAUTHORIZED);
    }
    Ok((super::identity(name, &rec)?, until))
}
pub(super) async fn authenticate(db: &Db, headers: &HeaderMap) -> ApiResult<Identity> {
    Ok(load(db, &cookie(headers)?).await?.0)
}

#[derive(Deserialize)]
pub(super) struct Login {
    username: String,
    password: String,
}
pub(super) async fn login(
    State(db): State<Db>,
    headers: HeaderMap,
    Json(form): Json<Login>,
) -> ApiResult<Response> {
    same_origin(&headers)?;
    let user = check_key(&db, &form.username, &form.password).await?;
    start(&db, &user).await
}
pub(super) async fn start(db: &Db, user: &Identity) -> ApiResult<Response> {
    let g = format!("{}sessions", db.ns);
    let old = format!("GRAPH <{g}> {{ ?id a:session ?s ; a:expires ?e }}");
    db.post(
        "update",
        &format!(
            "DELETE {{ {old} }} WHERE {{ {old} FILTER (?e <= {}) }}",
            Utc::now().timestamp()
        ),
    )
    .await?;
    issue(db, user, Utc::now().timestamp() + MAX_LIFE).await
}
pub(super) async fn refresh(State(db): State<Db>, headers: HeaderMap) -> ApiResult<Response> {
    let id = cookie(&headers)?;
    let (user, until) = load(&db, &id).await?;
    remove(&db, &id).await?;
    issue(&db, &user, until).await
}
pub(super) async fn logout(State(db): State<Db>, headers: HeaderMap) -> ApiResult<Response> {
    same_origin(&headers)?;
    if let Ok(id) = cookie(&headers) {
        if let Err(code) = remove(&db, &id).await {
            if code != Code::UNAUTHORIZED {
                return Err(code);
            }
        }
    }
    Ok(response("", 0))
}
pub(super) async fn me(Extension(user): Extension<Identity>) -> Json<Value> {
    Json(
        json!({"runtime":"indentiadb","id":user.id,"username":user.name,"email":"","is_admin":user.admin,"totp_enabled":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_responses_set_and_clear_separate_cookies() {
        for (token, ttl, marker) in [("session-token", LIFE, "1"), ("", 0, "")] {
            let response = response(token, ttl);
            let cookies: Vec<_> = response
                .headers()
                .get_all(SET_COOKIE)
                .iter()
                .map(|header| header.to_str().unwrap())
                .collect();
            let credential = format!(
                "{COOKIE}={token}; Max-Age={ttl}; Path=/; Secure; HttpOnly; SameSite=Strict"
            );
            let hint =
                format!("{SESSION_HINT}={marker}; Max-Age={ttl}; Path=/; Secure; SameSite=Strict");
            assert_eq!(cookies.len(), 2);
            assert!(cookies.contains(&credential.as_str()), "{cookies:?}");
            assert!(cookies.contains(&hint.as_str()), "{cookies:?}");
        }
    }
}
