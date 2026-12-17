-- Key pairs of the Artifactory key pair API become native signing keys
-- (review finding 4 of wave `formats`). One key store: a pair shows in the
-- native key admin, audit and rotation, and a repository signs its metadata
-- with one key whichever API built its index.
--
-- `signing_keys` holds the key material. This table only binds the
-- Artifactory `pairName` (unique there, unlike `signing_keys.name`) and its
-- `alias` to the key the pair was created as; after a native rotation the
-- name stands for the successor (the `rotated_from` chain). `passphrase_enc`
-- is set only on a key moved here from `compat_fmt_keypairs`: new pairs are
-- stored with an unlocked primary key, like the native keys.
CREATE TABLE IF NOT EXISTS compat_fmt_keypair_names (
    pair_name       TEXT PRIMARY KEY,
    signing_key_id  UUID NOT NULL UNIQUE REFERENCES signing_keys(id) ON DELETE CASCADE,
    alias           TEXT NOT NULL DEFAULT '',
    passphrase_enc  BYTEA
);

-- Move the pairs of 702. Both tables encrypt with CredentialEncryption under
-- JWT_SECRET, so the encrypted private key moves unchanged. The algorithm of
-- a moved key is unknown here; it only steers what a native rotation
-- generates. A moved RSA key may be PKCS#1 PEM, which the compat signers read
-- (and the native RSA signer does not); pairs registered from now on are
-- stored as PKCS#8.
DO $$
BEGIN
    IF to_regclass('compat_fmt_keypairs') IS NOT NULL THEN
        ALTER TABLE compat_fmt_keypairs
            ADD COLUMN IF NOT EXISTS moved_to UUID NOT NULL DEFAULT gen_random_uuid();
        INSERT INTO signing_keys (id, repository_id, name, key_type, public_key_pem,
                                  private_key_enc, algorithm, is_active, created_at)
        SELECT moved_to, NULL, name, lower(pair_type), public_key, private_key_enc,
               'rsa4096', true, created_at
        FROM compat_fmt_keypairs;
        INSERT INTO compat_fmt_keypair_names (pair_name, signing_key_id, alias, passphrase_enc)
        SELECT name, moved_to, alias, passphrase_enc FROM compat_fmt_keypairs;
        INSERT INTO signing_key_audit (signing_key_id, action, details)
        SELECT moved_to, 'created',
               jsonb_build_object('source', 'artifactory-keypair-api', 'pairName', name,
                                  'alias', alias, 'movedFrom', 'compat_fmt_keypairs')
        FROM compat_fmt_keypairs;
        DROP TABLE compat_fmt_keypairs;
    END IF;
END $$;

-- A repository's primaryKeyPairRef is its native metadata key from now on.
INSERT INTO repository_signing_config (repository_id, signing_key_id, sign_metadata)
SELECT c.repository_id, n.signing_key_id, true
FROM compat_repo_config c
JOIN compat_fmt_keypair_names n ON n.pair_name = c.config->>'primaryKeyPairRef'
ON CONFLICT (repository_id) DO UPDATE
SET signing_key_id = EXCLUDED.signing_key_id, sign_metadata = true, updated_at = NOW();
