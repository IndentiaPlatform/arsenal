//! Native registry OIDC. One operator-configured issuer per instance.
//! A verified (issuer, subject) selects an existing account. Its current
//! grants and activation status remain authoritative on every request.
use super::{
    db::{sha, ApiResult, Db},
    session, Code, Extension, HeaderMap, Json, Router, State,
};
use anyhow::{ensure, Context};
use axum::{
    extract::Query,
    http::header::{COOKIE, REFERRER_POLICY, SET_COOKIE},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use openidconnect::{
    core::{CoreAuthenticationFlow, CoreClient, CoreJwsSigningAlgorithm, CoreProviderMetadata},
    AccessTokenHash, AuthType, AuthorizationCode, ClientId, ClientSecret, CsrfToken,
    EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpRequest, HttpResponse, IssuerUrl, Nonce,
    OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, TokenResponse,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const COOKIE_NAME: &str = "__Host-arsenal-oidc";
const LIMIT: usize = 2048;
const AUTH_TIME: u64 = 300;
const EXCHANGE_TIME: u64 = 60;
type Client = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;
type Accounts = HashMap<String, String>;

struct Authorization {
    client: Arc<Client>,
    verifier: PkceCodeVerifier,
    nonce: Nonce,
}
struct Pending<T> {
    expires: Instant,
    binding: String,
    value: T,
}
struct Tickets<T>(Mutex<HashMap<String, Pending<T>>>);
impl<T> Tickets<T> {
    fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
    fn insert(&self, key: &str, binding: &str, value: T, seconds: u64) -> ApiResult<()> {
        let now = Instant::now();
        let mut map = self.0.lock().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        map.retain(|_, entry| entry.expires > now);
        if map.len() >= LIMIT {
            return Err(Code::TOO_MANY_REQUESTS);
        }
        map.insert(
            sha(key),
            Pending {
                expires: now + Duration::from_secs(seconds),
                binding: sha(binding),
                value,
            },
        );
        Ok(())
    }
    fn take(&self, key: &str, binding: &str) -> ApiResult<T> {
        let mut map = self.0.lock().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        let key = sha(key);
        if map
            .get(&key)
            .is_some_and(|p| p.expires > Instant::now() && p.binding == sha(binding))
        {
            return map.remove(&key).map(|p| p.value).ok_or(Code::UNAUTHORIZED);
        }
        Err(Code::UNAUTHORIZED)
    }
}

struct Provider {
    name: String,
    issuer: IssuerUrl,
    client_id: ClientId,
    secret: Option<ClientSecret>,
    auth_type: AuthType,
    redirect: RedirectUrl,
    frontend: String,
    accounts: Accounts,
    http: reqwest::Client,
    cached: tokio::sync::Mutex<Option<(Instant, Arc<Client>)>>,
    logins: Tickets<Authorization>,
    exchanges: Tickets<String>,
}
fn https(raw: &str) -> anyhow::Result<reqwest::Url> {
    let url = reqwest::Url::parse(raw)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none(),
        "Expected an HTTPS URL without user info, query or fragment"
    );
    Ok(url)
}
fn bindings(issuer: &str, raw: &str) -> anyhow::Result<Accounts> {
    let mut by_issuer: HashMap<String, Accounts> =
        serde_json::from_str(raw).context("Invalid ARSENAL_OIDC_BINDINGS")?;
    let accounts = by_issuer
        .remove(issuer)
        .context("Missing exact OIDC_ISSUER binding")?;
    ensure!(
        !accounts.is_empty()
            && accounts
                .iter()
                .all(|(s, a)| !s.is_empty() && !a.trim().is_empty()),
        "Expected explicit subject and account bindings"
    );
    Ok(accounts)
}
pub(super) fn router() -> anyhow::Result<Router<Db>> {
    use std::env::var;
    let raw = match var("ARSENAL_OIDC_BINDINGS") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => {
            return Ok(Router::new().route(
                "/api/v1/auth/sso/providers",
                get(|| async { Json(json!([])) }),
            ))
        }
        Err(e) => return Err(e.into()),
    };
    let issuer = var("OIDC_ISSUER").context("OIDC_ISSUER")?;
    https(&issuer)?;
    let accounts = bindings(&issuer, &raw)?;
    let public = https(&var("AK_EXTERNAL_URL").context("AK_EXTERNAL_URL")?)?;
    let frontend = public.path().trim_end_matches('/').to_owned();
    ensure!(!frontend.starts_with("//"), "Invalid frontend path");
    let redirect = RedirectUrl::new(format!(
        "{}/api/v1/auth/sso/oidc/callback",
        public.as_str().trim_end_matches('/')
    ))?;
    let client_id = var("OIDC_CLIENT_ID").context("OIDC_CLIENT_ID")?;
    ensure!(!client_id.trim().is_empty(), "Missing OIDC_CLIENT_ID");
    let secret = var("OIDC_CLIENT_SECRET")
        .ok()
        .filter(|s| !s.is_empty())
        .map(ClientSecret::new);
    ensure!(
        secret.is_some() || var("OIDC_PKCE_ENABLED").as_deref() == Ok("true"),
        "A public OIDC client requires explicit OIDC_PKCE_ENABLED=true"
    );
    let auth_type = match var("OIDC_TOKEN_AUTH_METHOD").as_deref() {
        Ok("client_secret_post") => AuthType::RequestBody,
        Ok("client_secret_basic") | Err(_) => AuthType::BasicAuth,
        _ => anyhow::bail!("Expected client_secret_post or client_secret_basic"),
    };
    let mut http = reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(path) = std::env::var_os("ARSENAL_OIDC_CA_FILE") {
        let certs = reqwest::Certificate::from_pem_bundle(&std::fs::read(path)?)?;
        ensure!(!certs.is_empty(), "No OIDC CA certificates");
        http = http.tls_certs_merge(certs);
    }
    let provider = Provider {
        name: var("OIDC_NAME").unwrap_or_else(|_| "OpenID Connect".to_string()),
        issuer: IssuerUrl::new(issuer)?,
        client_id: ClientId::new(client_id),
        secret,
        auth_type,
        redirect,
        frontend,
        accounts,
        http: http.build()?,
        cached: tokio::sync::Mutex::new(None),
        logins: Tickets::new(),
        exchanges: Tickets::new(),
    };
    Ok(Router::new()
        .route("/api/v1/auth/sso/providers", get(providers))
        .route("/api/v1/auth/sso/oidc/native/login", get(login))
        .route("/api/v1/auth/sso/oidc/callback", get(callback))
        .route("/api/v1/auth/sso/exchange", post(exchange))
        .layer(Extension(Arc::new(provider))))
}

impl Provider {
    // The workspace uses reqwest 0.13. Adapt its HTTP types without enabling
    // a second TLS stack or following redirects to an unadvertised endpoint.
    async fn request(http: reqwest::Client, request: HttpRequest) -> std::io::Result<HttpResponse> {
        let (parts, body) = request.into_parts();
        let mut response = http
            .request(parts.method, parts.uri.to_string())
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .map_err(std::io::Error::other)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(std::io::Error::other)? {
            if bytes.len() + chunk.len() > 1024 * 1024 {
                return Err(std::io::Error::other("OIDC response too large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut result = HttpResponse::new(bytes);
        *result.status_mut() = response.status();
        *result.headers_mut() = response.headers().clone();
        Ok(result)
    }
    async fn client(&self) -> ApiResult<Arc<Client>> {
        let mut cache = self.cached.lock().await;
        if let Some((at, client)) = &*cache {
            if at.elapsed() < Duration::from_secs(300) {
                return Ok(client.clone());
            }
        }
        let metadata = CoreProviderMetadata::discover_async(self.issuer.clone(), &|req| {
            Self::request(self.http.clone(), req)
        })
        .await
        .map_err(|_| Code::BAD_GATEWAY)?;
        if metadata.authorization_endpoint().url().scheme() != "https"
            || metadata
                .token_endpoint()
                .is_none_or(|url| url.url().scheme() != "https")
        {
            return Err(Code::BAD_GATEWAY);
        }
        let client = Arc::new(
            CoreClient::from_provider_metadata(
                metadata,
                self.client_id.clone(),
                self.secret.clone(),
            )
            .set_redirect_uri(self.redirect.clone())
            .set_auth_type(self.auth_type.clone()),
        );
        *cache = Some((Instant::now(), client.clone()));
        Ok(client)
    }
    async fn verify(&self, auth: Authorization, code: String) -> ApiResult<String> {
        let response = auth
            .client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|_| Code::BAD_GATEWAY)?
            .set_pkce_verifier(auth.verifier)
            .request_async(&|req| Self::request(self.http.clone(), req))
            .await
            .map_err(|_| Code::UNAUTHORIZED)?;
        let token = response.id_token().ok_or(Code::UNAUTHORIZED)?;
        let verifier = auth.client.id_token_verifier().set_allowed_algs([
            CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
            CoreJwsSigningAlgorithm::EcdsaP256Sha256,
        ]);
        let claims = token
            .claims(&verifier, &auth.nonce)
            .map_err(|_| Code::UNAUTHORIZED)?;
        if claims
            .authorized_party()
            .is_some_and(|azp| azp != &self.client_id)
            || (claims.audiences().len() > 1 && claims.authorized_party().is_none())
            || claims.issue_time() > chrono::Utc::now() + chrono::Duration::seconds(60)
        {
            return Err(Code::UNAUTHORIZED);
        }
        if let Some(expected) = claims.access_token_hash() {
            let hash = AccessTokenHash::from_token(
                response.access_token(),
                token.signing_alg().map_err(|_| Code::UNAUTHORIZED)?,
                token
                    .signing_key(&verifier)
                    .map_err(|_| Code::UNAUTHORIZED)?,
            )
            .map_err(|_| Code::UNAUTHORIZED)?;
            if &hash != expected {
                return Err(Code::UNAUTHORIZED);
            }
        }
        self.accounts
            .get(claims.subject().as_str())
            .cloned()
            .ok_or(Code::FORBIDDEN)
    }
}

fn binding(headers: &HeaderMap) -> ApiResult<&str> {
    headers
        .get(COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|all| {
            all.split(';')
                .find_map(|s| s.trim().strip_prefix(&format!("{COOKIE_NAME}=")))
        })
        .filter(|s| !s.is_empty())
        .ok_or(Code::UNAUTHORIZED)
}
fn cookie(value: &str, ttl: u64) -> String {
    format!("{COOKIE_NAME}={value}; Path=/; Max-Age={ttl}; Secure; HttpOnly; SameSite=Lax")
}
async fn providers(Extension(p): Extension<Arc<Provider>>) -> Json<Value> {
    Json(
        json!([{"id":"native","name":p.name,"provider_type":"oidc","login_url":"/api/v1/auth/sso/oidc/native/login"}]),
    )
}
async fn login(Extension(p): Extension<Arc<Provider>>) -> ApiResult<Response> {
    let client = p.client().await?;
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state, nonce) = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .set_pkce_challenge(challenge)
        .url();
    let browser = CsrfToken::new_random();
    p.logins.insert(
        state.secret(),
        browser.secret(),
        Authorization {
            client,
            verifier,
            nonce,
        },
        AUTH_TIME,
    )?;
    Ok((
        [(
            SET_COOKIE,
            cookie(browser.secret(), AUTH_TIME + EXCHANGE_TIME),
        )],
        Redirect::to(url.as_str()),
    )
        .into_response())
}

#[derive(Deserialize)]
struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}
async fn callback(
    Extension(p): Extension<Arc<Provider>>,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> Response {
    let result: ApiResult<String> = async {
        let binding = binding(&headers)?;
        let auth = p
            .logins
            .take(&query.state.ok_or(Code::UNAUTHORIZED)?, binding)?;
        if query.error.is_some() || query.iss.is_some_and(|iss| iss != p.issuer.as_str()) {
            return Err(Code::UNAUTHORIZED);
        }
        let account = p
            .verify(
                auth,
                query
                    .code
                    .filter(|s| !s.is_empty())
                    .ok_or(Code::UNAUTHORIZED)?,
            )
            .await?;
        let ticket = CsrfToken::new_random();
        p.exchanges
            .insert(ticket.secret(), binding, account, EXCHANGE_TIME)?;
        Ok(format!("code={}", urlencoding::encode(ticket.secret())))
    }
    .await;
    let args = result.unwrap_or_else(|_| "error=access_denied".to_string());
    (
        [(REFERRER_POLICY, "no-referrer")],
        Redirect::to(&format!("{}/callback?{args}", p.frontend)),
    )
        .into_response()
}
#[derive(Deserialize)]
struct Exchange {
    code: String,
}
async fn exchange(
    Extension(p): Extension<Arc<Provider>>,
    State(db): State<Db>,
    headers: HeaderMap,
    Json(body): Json<Exchange>,
) -> ApiResult<Response> {
    session::same_origin(&headers)?;
    if headers
        .get("x-requested-with")
        .is_none_or(|v| v != "XMLHttpRequest")
    {
        return Err(Code::FORBIDDEN);
    }
    let name = p.exchanges.take(&body.code, binding(&headers)?)?;
    let rec = db
        .read("accounts", &name)
        .await?
        .ok_or(Code::UNAUTHORIZED)?;
    let user = super::identity(&name, &rec)?;
    let mut response = session::start(&db, &user).await?;
    response.headers_mut().append(
        SET_COOKIE,
        cookie("", 0)
            .parse()
            .map_err(|_| Code::INTERNAL_SERVER_ERROR)?,
    );
    Ok(response)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_use_tickets_match_one_browser_and_expire() {
        let tickets = Tickets::new();
        tickets.insert("state", "browser", 1, 5).unwrap();
        assert_eq!(tickets.take("state", "other"), Err(Code::UNAUTHORIZED));
        assert_eq!(tickets.take("state", "browser"), Ok(1));
        assert_eq!(tickets.take("state", "browser"), Err(Code::UNAUTHORIZED));
        tickets.insert("state", "browser", 2, 0).unwrap();
        assert_eq!(tickets.take("state", "browser"), Err(Code::UNAUTHORIZED));
    }
    #[test]
    fn subject_mappings_are_issuer_scoped() {
        let raw = r#"{"https://id.test/realms/a":{"sub":"reader"}}"#;
        assert!(bindings("https://id.test/realms/b", raw).is_err());
        assert_eq!(
            bindings("https://id.test/realms/a", raw).unwrap()["sub"],
            "reader"
        );
        assert!(https("https://id.test/realms/a").is_ok());
        assert!(https("http://id.test").is_err());
    }
}
