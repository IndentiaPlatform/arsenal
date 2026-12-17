-- Wave rest review (M6): the leftover compat switches (`workers.enabled`,
-- `mcp.integration`, ...) live in the tools wave's key -> JSONB store
-- `compat_settings` (1109) instead of a second table of the same shape.
-- Their keys are dotted (`workers.enabled`), the tools keys are not
-- (`logshipping`), so the two sets cannot collide.
INSERT INTO compat_settings (key, document, updated_at)
SELECT key, value, updated_at FROM compat_lt_settings
ON CONFLICT (key) DO NOTHING;

DROP TABLE IF EXISTS compat_lt_settings;
