-- Key pairs of the Artifactory key pair API (compat formats wave,
-- PLAN-formats F0.6): `POST /artifactory/api/security/keypair`.
--
-- A named GPG or RSA key pair, referenced from repository configuration by
-- `primaryKeyPairRef` / `secondaryKeyPairRef` and used to sign generated
-- metadata (Debian Release, repomd.xml, APKINDEX, ...). The private key and
-- its passphrase are encrypted with the same key as `signing_keys`
-- (`services::encryption::CredentialEncryption`, derived from JWT_SECRET).
CREATE TABLE IF NOT EXISTS compat_fmt_keypairs (
    name            TEXT PRIMARY KEY,
    pair_type       TEXT NOT NULL CHECK (pair_type IN ('GPG', 'RSA')),
    alias           TEXT NOT NULL DEFAULT '',
    public_key      TEXT NOT NULL,
    private_key_enc BYTEA NOT NULL,
    passphrase_enc  BYTEA,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
