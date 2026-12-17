-- Access-token metadata of the access wave (compat/PLAN-access.md task 4.5,
-- REQ-ACCESS-035).
--
-- `force_revocable`: the token was minted with `force_revocable=true`. A
-- persisted, non-refreshable token living less than the revocability
-- threshold (6 h) cannot be revoked unless this flag is set. A flagged token
-- is also persisted (its metadata is served by the list and `GET <id>`).
ALTER TABLE compat_access_tokens
    ADD COLUMN IF NOT EXISTS force_revocable BOOLEAN NOT NULL DEFAULT false;
