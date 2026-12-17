-- Orphan tables after the wave merges (review finding A6).
--
-- Each table below belonged to a wave module the merge replaced by another
-- wave's implementation of the same API; no code reads or writes it any more:
--
-- - compat_cu_replications (801): lifecycle's same-host replication store;
--   replication is core's `compat::replication` (`compat_af_replications`).
-- - compat_pf_subscriptions, compat_pf_subscription_webhooks (1040):
--   platform's event subscription store; subscriptions are the tools wave's
--   `compat::events::subscriptions` (`compat_event_subscriptions`, 1100).
-- - compat_fd_replications (1071): access's single-target push replication
--   store, likewise replaced by `compat::replication`.
DROP TABLE IF EXISTS compat_cu_replications;
DROP TABLE IF EXISTS compat_pf_subscription_webhooks;
DROP TABLE IF EXISTS compat_pf_subscriptions;
DROP TABLE IF EXISTS compat_fd_replications;
