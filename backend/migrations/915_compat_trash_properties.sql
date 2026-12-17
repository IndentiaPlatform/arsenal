-- Trash properties (compat/PLAN-core.md task 3.8, REQ-AF-STORAGE-014).
--
-- A compat delete is the fork's soft delete: the `artifacts` row stays, with
-- `is_deleted = true`, and is what `auto-trashcan/<repo>/<path>` shows. Its
-- Artifactory properties move here at delete time, joined by the `trash.*`
-- keys, so a live re-upload of the same path does not see them. A restore
-- moves them back (without `trash.*`); a purge of the row drops them.
CREATE TABLE IF NOT EXISTS compat_trash_properties (
    artifact_id UUID NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    key         TEXT NOT NULL,
    value       TEXT NOT NULL DEFAULT '',
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (artifact_id, key, value)
);
