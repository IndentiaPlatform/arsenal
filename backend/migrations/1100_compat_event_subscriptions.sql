-- Event-service subscriptions and their delivery queue (compat layer, tools
-- wave tasks 0.7 and 2.2-2.4).
--
-- `/event/api/v1/subscriptions` is the JFrog platform's webhook service. A
-- subscription is stored as the document the client sent (`document`), with
-- the columns the emitter filters on lifted out: `domain`, `event_types`,
-- `enabled` and `project_key`. Handler secrets are kept apart, encrypted with
-- `services::webhook_secret_crypto`, so the document never holds plaintext.
--
-- `compat_event_deliveries` is the queue the emitter writes (one row per
-- matching subscription and event) and the delivery worker drains.

CREATE TABLE IF NOT EXISTS compat_event_subscriptions (
    key          TEXT PRIMARY KEY,
    domain       TEXT NOT NULL,
    event_types  TEXT[] NOT NULL DEFAULT '{}',
    enabled      BOOLEAN NOT NULL DEFAULT TRUE,
    project_key  TEXT,
    document     JSONB NOT NULL,
    created_by   UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- The emitter's only query: enabled subscriptions of one domain.
CREATE INDEX IF NOT EXISTS idx_compat_event_subscriptions_enabled_domain
    ON compat_event_subscriptions (domain) WHERE enabled;

CREATE TABLE IF NOT EXISTS compat_event_subscription_secrets (
    subscription_key  TEXT NOT NULL
        REFERENCES compat_event_subscriptions(key) ON DELETE CASCADE ON UPDATE CASCADE,
    handler_index     INTEGER NOT NULL,
    -- '' for the predefined handler's single `secret`.
    name              TEXT NOT NULL,
    secret_encrypted  BYTEA NOT NULL,
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (subscription_key, handler_index, name)
);

CREATE TABLE IF NOT EXISTS compat_event_deliveries (
    id                BIGSERIAL PRIMARY KEY,
    subscription_key  TEXT NOT NULL
        REFERENCES compat_event_subscriptions(key) ON DELETE CASCADE ON UPDATE CASCADE,
    domain            TEXT NOT NULL,
    event_type        TEXT NOT NULL,
    data              JSONB NOT NULL,
    status            TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'delivered', 'failed')),
    attempts          INTEGER NOT NULL DEFAULT 0,
    next_attempt_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_error        TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    delivered_at      TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_compat_event_deliveries_pending
    ON compat_event_deliveries (next_attempt_at, id) WHERE status = 'pending';
