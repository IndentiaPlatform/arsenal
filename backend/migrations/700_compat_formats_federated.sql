-- Federated repositories (compat formats wave, PLAN-formats F0.3).
--
-- A federated repository is stored as a fork local repository; its compat
-- row records the Artifactory class `federated`. No data change.
ALTER TABLE compat_repo_config DROP CONSTRAINT IF EXISTS compat_repo_config_rclass_check;
ALTER TABLE compat_repo_config ADD CONSTRAINT compat_repo_config_rclass_check
    CHECK (rclass IN ('local', 'remote', 'virtual', 'federated'));
