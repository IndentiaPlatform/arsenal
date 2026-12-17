-- Trusted certificates of the platform (compat/PLAN-access.md task 10.1,
-- REQ-PLATFORM-013, 014): a certificate and its private key per alias, as
-- posted to /artifactory/api/system/security/certificates/<alias>. The key
-- is encrypted with the fork's credential key and never read back out; the
-- listed fields are extracted once, on upload.
CREATE TABLE IF NOT EXISTS compat_pf_certificates (
    alias           TEXT PRIMARY KEY,
    certificate_pem TEXT NOT NULL,
    key_encrypted   BYTEA NOT NULL,
    issued_to       TEXT NOT NULL,
    issued_by       TEXT NOT NULL,
    issued_on       TIMESTAMPTZ NOT NULL,
    valid_until     TIMESTAMPTZ NOT NULL,
    fingerprint     TEXT NOT NULL,
    created_by      UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
