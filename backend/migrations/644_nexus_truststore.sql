-- Nexus trust store (wave nexus, N4.7, REQ-NEXUS-SECURITY-034).
--
-- Certificates an administrator trusts for outbound TLS (proxy repositories
-- whose upstream is signed by an internal CA). Keyed by the upper-case
-- colon-separated SHA-1 fingerprint of the DER, which is also the Nexus `id`.
-- `pem` is the request body byte for byte; every outbound client the backend
-- builds adds these as extra roots (compat::nexus::security::truststore).
CREATE TABLE IF NOT EXISTS nexus_truststore (
    fingerprint TEXT PRIMARY KEY,
    pem         TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
