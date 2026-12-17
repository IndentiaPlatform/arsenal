-- The platform base URL an event happened on (tools wave task 2.4).
--
-- A delivery renders `.jpd_origin` from it, and the worker recognises a
-- handler URL on that origin as the platform itself (delivered over the
-- backend's own listener, not through the outbound SSRF-guarded client).
-- NULL for rows queued before this column existed: the worker then falls
-- back to `AK_EXTERNAL_URL`, else the bind address.

ALTER TABLE compat_event_deliveries ADD COLUMN IF NOT EXISTS jpd_origin TEXT;
