-- One Terraform state backend workspace store (review finding A7,
-- REQ-AF-STORAGE-027, REQ-ACCESS-107).
--
-- Three waves each kept their own workspace table: core's
-- `compat_terraform_workspaces` (914), access's `compat_pf_tf_workspaces`
-- (1060) and formats' `compat_fmt_tf_workspaces` / `compat_fmt_tf_state_versions`
-- (705, 706). A workspace made through one was "not found" through the
-- others. `compat::formats_ext::terraform` now serves the whole backend on
-- the 914 table, so the other workspaces move there (a name the 914 table
-- already holds keeps its row) and the other tables go.
--
-- Formats' state versions are not carried over: they point at files laid
-- out `<workspace>/state/<sv-id>.tfstate`, which the kept backend does not
-- read (its state is `workspaces/<name>/state.latest.json`). Those files stay
-- in their repositories; the workspace starts without a current state.

INSERT INTO compat_terraform_workspaces (repository_id, name, locked, created_at)
SELECT repository_id, name, locked, created_at
FROM compat_pf_tf_workspaces
ON CONFLICT (repository_id, name) DO NOTHING;

DO $$
BEGIN
    IF to_regclass('compat_fmt_tf_workspaces') IS NOT NULL THEN
        INSERT INTO compat_terraform_workspaces
            (repository_id, name, locked, lock_reason, locked_by, locked_at, created_at)
        SELECT w.repository_id, w.name, w.locked, w.lock_reason, u.username,
               CASE WHEN w.locked THEN w.updated_at END, w.created_at
        FROM compat_fmt_tf_workspaces w
        LEFT JOIN users u ON u.id = w.locked_by
        ON CONFLICT (repository_id, name) DO NOTHING;
    END IF;
END $$;

DROP TABLE IF EXISTS compat_pf_tf_workspaces;
DROP TABLE IF EXISTS compat_fmt_tf_state_versions;
DROP TABLE IF EXISTS compat_fmt_tf_workspaces;
