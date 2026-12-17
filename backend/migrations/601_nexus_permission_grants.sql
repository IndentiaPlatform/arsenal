-- Native permission rows written by the Nexus layer (wave nexus, N0.3
-- "projection onto native enforcement").
--
-- A Nexus role that grants `repository-view <fmt> <repo> <action>` is
-- projected onto the fork's own `permissions` table (one row per principal
-- and repository, the union of the actions), so the native API, the
-- Artifactory layer and `/v2` see the same access as `/repository/...`.
-- The rows the Nexus layer wrote are listed here; they are recomputed after
-- every change, and a row the native API (or the Artifactory layer) owns is
-- never touched.
--
-- 600 is reserved for `nexus_settings` (N0.6).
CREATE TABLE IF NOT EXISTS nexus_permission_grants (
    permission_id UUID PRIMARY KEY REFERENCES permissions(id) ON DELETE CASCADE
);
