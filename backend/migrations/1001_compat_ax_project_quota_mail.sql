-- Access project field the native `projects` row and the 1000 config row
-- lack: whether storage-quota mails go out (REQ-ACCESS-022, default on).
ALTER TABLE compat_ax_project_config
    ADD COLUMN IF NOT EXISTS storage_quota_email_notification BOOLEAN NOT NULL DEFAULT true;
