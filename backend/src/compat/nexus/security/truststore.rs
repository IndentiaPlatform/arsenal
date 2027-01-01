//! `/v1/security/ssl/truststore` (REQ-NEXUS-SECURITY-034): certificates the
//! administrator trusts for outbound TLS.
//!
//! Stored in `nexus_truststore` (migration 644) and mirrored in a process
//! cache that the outbound client builders read synchronously:
//! [`roots`] is added to every client `services::http_client` builds, and
//! [`shared_client`] swaps the proxy's long-lived shared upstream client for
//! one rebuilt with the current roots once the store has content. Nexus
//! scopes trust to `useTrustStore:true` repositories; here a trusted
//! certificate is trusted by every outbound client (an extra root never
//! weakens verification of anything else).
//!
//! A refresher re-reads the table so other replicas pick changes up; the
//! write handlers refresh this process at once.

use std::sync::{Mutex, RwLock};
use std::time::Duration;

use arsenal_store::StorePool;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get},
    Json, Router,
};
use base64::Engine;
use x509_cert::der::Decode;

use crate::api::SharedState;
use crate::compat::nexus::error::{NexusError, NexusResult};

use super::ssl::{certificate_object, CertificateXo};

pub const TRUSTSTORE: &str = "/service/rest/v1/security/ssl/truststore";
pub const TRUSTSTORE_ID: &str = "/service/rest/v1/security/ssl/truststore/{id}";

/// How often the refresher re-reads the table (other replicas' changes).
const REFRESH_EVERY: Duration = Duration::from_secs(30);

const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const END: &str = "-----END CERTIFICATE-----";

pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(TRUSTSTORE, get(list).post(add))
        .route(TRUSTSTORE_ID, delete(remove))
}

// ------------------------------------------------------------ process cache

/// The trusted DER certificates and a generation that changes whenever the
/// set does (0 = never loaded with content: nothing to add).
#[derive(Default)]
struct Loaded {
    generation: u64,
    ders: Vec<Vec<u8>>,
}

static LOADED: RwLock<Loaded> = RwLock::new(Loaded {
    generation: 0,
    ders: Vec::new(),
});

/// The shared upstream client rebuilt for a generation.
static SHARED: Mutex<Option<(u64, reqwest::Client)>> = Mutex::new(None);

/// Replace the cached set; bumps the generation when it changed. A first
/// load of an empty store keeps generation 0.
fn set_loaded(mut ders: Vec<Vec<u8>>) {
    ders.sort();
    if let Ok(mut g) = LOADED.write() {
        if g.ders != ders && !(g.generation == 0 && ders.is_empty()) {
            g.generation += 1;
            g.ders = ders;
        }
    }
}

fn generation() -> u64 {
    LOADED.read().map(|g| g.generation).unwrap_or(0)
}

/// The trusted certificates as extra roots for a `reqwest` client builder.
pub fn roots() -> Vec<reqwest::Certificate> {
    LOADED
        .read()
        .map(|g| {
            g.ders
                .iter()
                .filter_map(|d| reqwest::Certificate::from_der(d).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// `base` while the store never had content, otherwise a client `rebuild`
/// built (through the builders that add [`roots`]) for the current
/// generation, cached until the set changes.
pub fn shared_client(
    base: &reqwest::Client,
    rebuild: impl FnOnce() -> reqwest::Client,
) -> reqwest::Client {
    let generation = generation();
    if generation == 0 {
        return base.clone();
    }
    let Ok(mut slot) = SHARED.lock() else {
        return base.clone();
    };
    match slot.as_ref() {
        Some((g, client)) if *g == generation => client.clone(),
        _ => {
            let client = rebuild();
            *slot = Some((generation, client.clone()));
            client
        }
    }
}

/// Re-read the table into the process cache.
pub async fn refresh(db: &StorePool) -> Result<(), arsenal_store::Error> {
    let rows = load_rows(db).await?;
    set_loaded(rows.iter().filter_map(|(_, pem)| pem_to_der(pem)).collect());
    Ok(())
}

pub fn spawn_refresher(db: StorePool) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    handle.spawn(async move {
        loop {
            if let Err(err) = refresh(&db).await {
                tracing::debug!(error = %err, "nexus trust store not loaded");
            }
            tokio::time::sleep(REFRESH_EVERY).await;
        }
    });
}

// -------------------------------------------------------------- PEM / store

/// The DER of the first `CERTIFICATE` block of `pem`, when it parses as an
/// X.509 certificate.
fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    let start = pem.find(BEGIN)? + BEGIN.len();
    let len = pem[start..].find(END)?;
    let b64: String = pem[start..start + len]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let der = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    x509_cert::Certificate::from_der(&der).ok()?;
    Some(der)
}

/// The certificate object of a stored or posted PEM.
fn object_of(pem: &str) -> Option<CertificateXo> {
    let der = pem_to_der(pem)?;
    certificate_object(&der, pem.to_string())
}

fn invalid(body: &str) -> NexusError {
    NexusError::star(
        StatusCode::BAD_REQUEST,
        format!(
            "The certificate is invalid. Failed to parse valid certificate from expected PEM formatted certificate:\n{body}"
        ),
    )
}

fn duplicate(id: &str) -> NexusError {
    NexusError::star(
        StatusCode::CONFLICT,
        format!("A certificate already exists with the id: '{id}'."),
    )
}

fn not_found(id: &str) -> NexusError {
    NexusError::star(
        StatusCode::NOT_FOUND,
        format!("No certificate with alias '{id}' in trust store."),
    )
}

fn db_err(err: arsenal_store::Error) -> NexusError {
    NexusError::server_text(err.to_string())
}

async fn load_rows(db: &StorePool) -> Result<Vec<(String, String)>, arsenal_store::Error> {
    arsenal_store::query_as(
        "SELECT fingerprint, pem FROM nexus_truststore ORDER BY created_at, fingerprint",
    )
    .fetch_all(db)
    .await
}

async fn refresh_now(db: &StorePool) {
    if let Err(err) = refresh(db).await {
        tracing::warn!(error = %err, "nexus trust store not reloaded");
    }
}

// ----------------------------------------------------------------- handlers

async fn list(State(state): State<SharedState>) -> NexusResult<Response> {
    let rows = load_rows(&state.db).await.map_err(db_err)?;
    let objects: Vec<CertificateXo> = rows.iter().filter_map(|(_, pem)| object_of(pem)).collect();
    Ok(Json(objects).into_response())
}

async fn add(State(state): State<SharedState>, body: Bytes) -> NexusResult<Response> {
    let text = String::from_utf8_lossy(&body).into_owned();
    let xo = object_of(&text).ok_or_else(|| invalid(&text))?;
    let inserted = arsenal_store::query(
        "INSERT INTO nexus_truststore (fingerprint, pem) VALUES ($1, $2) \
         ON CONFLICT (fingerprint) DO NOTHING",
    )
    .bind(&xo.id)
    .bind(&text)
    .execute(&state.db)
    .await
    .map_err(db_err)?
    .rows_affected();
    if inserted == 0 {
        return Err(duplicate(&xo.id));
    }
    refresh_now(&state.db).await;
    Ok((StatusCode::CREATED, Json(xo)).into_response())
}

async fn remove(State(state): State<SharedState>, Path(id): Path<String>) -> NexusResult<Response> {
    let deleted = arsenal_store::query("DELETE FROM nexus_truststore WHERE fingerprint = $1")
        .bind(&id)
        .execute(&state.db)
        .await
        .map_err(db_err)?
        .rows_affected();
    if deleted == 0 {
        return Err(not_found(&id));
    }
    refresh_now(&state.db).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::super::ssl::fingerprint;
    use super::*;

    fn cert_pem(cn: &str) -> String {
        let mut params = rcgen::CertificateParams::new(vec![cn.into()]).unwrap();
        let mut dn = rcgen::DistinguishedName::new();
        dn.push(rcgen::DnType::CommonName, cn);
        params.distinguished_name = dn;
        let key = rcgen::KeyPair::generate().unwrap();
        params.self_signed(&key).unwrap().pem()
    }

    #[test]
    fn pem_round_trips_to_the_object() {
        let pem = cert_pem("t.example.invalid");
        let xo = object_of(&pem).unwrap();
        assert_eq!(xo.pem, pem);
        assert_eq!(xo.id, fingerprint(&pem_to_der(&pem).unwrap()));
        assert_eq!(xo.subject_common_name.as_deref(), Some("t.example.invalid"));
    }

    #[test]
    fn surrounding_text_and_crlf_are_tolerated() {
        let pem = cert_pem("u.example.invalid").replace('\n', "\r\n");
        let wrapped = format!("subject=whatever\r\n{pem}\r\n");
        assert!(object_of(&wrapped).is_some());
    }

    #[test]
    fn garbage_and_broken_pem_are_invalid() {
        assert!(object_of("garbage").is_none());
        assert!(object_of("").is_none());
        assert!(object_of(&format!("{BEGIN}\nAAAA\n{END}\n")).is_none());
        assert!(object_of(&format!("{BEGIN}\n!!!\n{END}\n")).is_none());
        let pem = cert_pem("v.example.invalid");
        assert!(object_of(pem.trim_end().trim_end_matches(END)).is_none());
    }

    #[test]
    fn error_texts() {
        let body = |e: NexusError| {
            let r = e.into_response();
            let s = r.status();
            (s, r)
        };
        assert_eq!(body(invalid("x")).0, StatusCode::BAD_REQUEST);
        assert_eq!(body(duplicate("A")).0, StatusCode::CONFLICT);
        assert_eq!(body(not_found("A")).0, StatusCode::NOT_FOUND);
    }

    #[test]
    fn cache_generation_and_shared_client() {
        // empty first load keeps generation 0: the base client is used
        set_loaded(Vec::new());
        let base = reqwest::Client::new();
        let mut rebuilt = 0;
        let _ = shared_client(&base, || {
            rebuilt += 1;
            reqwest::Client::new()
        });
        assert_eq!(rebuilt, 0);
        assert!(roots().is_empty());

        let der = pem_to_der(&cert_pem("w.example.invalid")).unwrap();
        set_loaded(vec![der.clone()]);
        let g = generation();
        assert!(g >= 1);
        assert_eq!(roots().len(), 1);
        // same set: no new generation
        set_loaded(vec![der]);
        assert_eq!(generation(), g);
        let _ = shared_client(&base, || {
            rebuilt += 1;
            reqwest::Client::new()
        });
        let _ = shared_client(&base, || {
            rebuilt += 1;
            reqwest::Client::new()
        });
        assert_eq!(rebuilt, 1, "one rebuild per generation");
        // emptied again: a new generation (the rebuilt client drops the root)
        set_loaded(Vec::new());
        assert_eq!(generation(), g + 1);
        assert!(roots().is_empty());
    }
}
