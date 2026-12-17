-- Nexus bearer secrets are not stored in the clear (wave nexus review, M4).
--
-- `nexus_realm_tokens.key` now holds a digest of the realm key (the first 128
-- bits of its SHA-256, as a UUID) and is what a presented key is looked up
-- by. Issuing a key again must return the same key, so the key itself is kept
-- in `key_sealed`, encrypted with the native credential key. Rows written
-- before this migration are converted by the backend at startup (sealing
-- needs the application key).
ALTER TABLE nexus_realm_tokens ADD COLUMN IF NOT EXISTS key_sealed TEXT;

-- `nexus_sessions.id` now holds a digest of the `NXSESSIONID` cookie. The
-- existing rows are keyed by the clear cookie and can not be converted to
-- anything a client still presents usefully; UI sessions are short-lived, so
-- they are ended.
DELETE FROM nexus_sessions;
