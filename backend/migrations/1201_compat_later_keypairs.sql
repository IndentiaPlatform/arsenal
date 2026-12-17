-- Key pairs of the Artifactory key pair API whose type the native key store
-- cannot hold (wave `rest`, compat/PLAN-rest.md task 3.6, REQ-LATER-MISC-047):
-- `ECDSA` and `ED25519`. Signing pairs (`RSA`, `GPG`) stay native
-- `signing_keys` rows named in `compat_fmt_keypair_names`; a `pairName` is
-- unique across both tables (the API checks both before it inserts).
-- The private key is encrypted with CredentialEncryption under JWT_SECRET,
-- like the native keys; it is never served.
CREATE TABLE IF NOT EXISTS compat_lt_keypairs (
    pair_name        TEXT PRIMARY KEY,
    pair_type        TEXT NOT NULL CHECK (pair_type IN ('ECDSA', 'ED25519')),
    alias            TEXT NOT NULL DEFAULT '',
    public_key       TEXT NOT NULL,
    private_key_enc  BYTEA NOT NULL,
    created_by       UUID,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
