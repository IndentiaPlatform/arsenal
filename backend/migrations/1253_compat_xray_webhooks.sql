-- Wave scan, phase 1 (compat/PLAN-scan.md task 1.4): Xray webhooks.
--
-- One row per `/xray/api/v1/webhooks` entry. Name and URL are each unique
-- (REQ-XRAY-POLICIES-040). The password is stored encrypted with the native
-- `webhook_secret_crypto` key and is never read back over the API.
-- Delivery (REQ-XRAY-POLICIES-077) is not built yet.
-- No native or other-wave table is altered.
CREATE TABLE IF NOT EXISTS compat_xr_webhooks (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name               TEXT NOT NULL UNIQUE,
    url                TEXT NOT NULL UNIQUE,
    description        TEXT,
    headers            JSONB,
    user_name          TEXT,
    password_encrypted BYTEA,
    use_proxy          BOOLEAN NOT NULL DEFAULT FALSE,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    modified_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);
