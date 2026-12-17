-- Revoke the compat encrypted passwords of users without a local password
-- (compat layer, sixth review N1 / R45).
--
-- The Artifactory encrypted password is an `api_tokens` row named
-- `artifactory-encrypted-password`: `*` scope, every repository, no expiry,
-- derived from the local password hash. R41 stopped minting it for a user
-- without a local password (an LDAP, SAML, OIDC or CI account, or a local row
-- with a NULL/empty hash), because rotating a directory password never
-- touches that hash, so the token would survive the rotation that answers a
-- leak. Rows minted before R41 are still live; revoke them once.
UPDATE api_tokens t
   SET revoked_at = NOW()
  FROM users u
 WHERE t.user_id = u.id
   AND t.name = 'artifactory-encrypted-password'
   AND t.revoked_at IS NULL
   AND (u.auth_provider::text <> 'local'
        OR u.password_hash IS NULL
        OR u.password_hash = '');

-- And keep it that way: whatever moves a user away from a local password
-- (a provider switch, a cleared hash) revokes the user's encrypted password
-- in the same statement, so no code path can forget to. The token
-- validation cache is the caller's to evict (`mark_api_token_revoked`).
CREATE OR REPLACE FUNCTION compat_revoke_encrypted_passwords_off_local()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE api_tokens
       SET revoked_at = NOW()
     WHERE user_id = NEW.id
       AND name = 'artifactory-encrypted-password'
       AND revoked_at IS NULL;
    RETURN NULL;
END;
$$;

DROP TRIGGER IF EXISTS compat_encrypted_password_off_local ON users;
CREATE TRIGGER compat_encrypted_password_off_local
    AFTER UPDATE OF auth_provider, password_hash ON users
    FOR EACH ROW
    WHEN (NEW.auth_provider::text <> 'local'
          OR NEW.password_hash IS NULL
          OR NEW.password_hash = '')
    EXECUTE FUNCTION compat_revoke_encrypted_passwords_off_local();
