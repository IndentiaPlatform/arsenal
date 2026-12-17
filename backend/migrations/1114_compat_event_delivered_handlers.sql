-- The handlers of a queued event that already received it (review
-- 2026-12-06, finding 17). A subscription with several handlers is retried
-- as one row; without this, a handler that succeeded got the event again on
-- every retry of a sibling that failed. Indexes into the subscription's
-- `handlers` list.
ALTER TABLE compat_event_deliveries
    ADD COLUMN IF NOT EXISTS delivered_handlers INTEGER[] NOT NULL DEFAULT '{}';
