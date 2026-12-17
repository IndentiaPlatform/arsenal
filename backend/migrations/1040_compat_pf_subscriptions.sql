-- Webhook subscriptions of the event service (compat/PLAN-access.md task 9.2,
-- REQ-PLATFORM-006..010, 023, 048). The document is stored masked (no
-- secret values); the secret values are kept apart, encrypted with the
-- fork's credential key. Every handler is one native `webhooks` row, so
-- delivery, retry and signing stay the fork's; the rows go with the
-- subscription, and a native row deleted elsewhere drops its link.
CREATE TABLE IF NOT EXISTS compat_pf_subscriptions (
    key               TEXT PRIMARY KEY,
    document          JSONB NOT NULL,
    secrets_encrypted BYTEA,
    created_by        UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS compat_pf_subscription_webhooks (
    subscription_key TEXT NOT NULL REFERENCES compat_pf_subscriptions(key) ON DELETE CASCADE,
    position         INTEGER NOT NULL,
    webhook_id       UUID NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    PRIMARY KEY (subscription_key, position)
);

CREATE INDEX IF NOT EXISTS compat_pf_subscription_webhooks_webhook
    ON compat_pf_subscription_webhooks (webhook_id);
