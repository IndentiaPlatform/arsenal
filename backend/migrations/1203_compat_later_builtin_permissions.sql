-- Built-in permission targets of a fresh Artifactory (wave `rest`, compat/PLAN-rest.md
-- task 3.9, REQ-LATER-MISC-033): `Anything` (every repository) and `Any Remote` (every
-- remote). Seeded without principals, so they grant nothing (in particular nothing to
-- `anonymous`) until an admin adds some through the v1 or v2 permissions API.
INSERT INTO compat_permission_targets (name, document) VALUES
    ('Anything', '{"name":"Anything","repo":{"repositories":["ANY"],"include-patterns":["**"],"exclude-patterns":[],"actions":{}}}'::jsonb),
    ('Any Remote', '{"name":"Any Remote","repo":{"repositories":["ANY REMOTE"],"include-patterns":["**"],"exclude-patterns":[],"actions":{}}}'::jsonb)
ON CONFLICT (name) DO NOTHING;
