-- Artifactory compat (wave lifecycle, review finding 8): the lifecycle
-- tables key projects by TEXT (`project_key`) with no FK to `projects`, so a
-- project deleted through the native API (`DELETE /api/v1/projects/<id>`)
-- left its stages, its lifecycle and its event subscriptions behind. A
-- trigger removes them with the project, whichever API deletes it.
-- Release bundle versions stay: they live in the project's bundle
-- repository, which the FK on `repositories.project_id` keeps (unassigned).

CREATE OR REPLACE FUNCTION compat_lc_project_deleted() RETURNS trigger AS $$
BEGIN
    DELETE FROM compat_lc_lifecycles WHERE project_key = OLD.key;
    DELETE FROM compat_lc_stages WHERE project_key = OLD.key;
    DELETE FROM compat_lc_event_subscriptions WHERE project_key = OLD.key;
    RETURN OLD;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS compat_lc_project_deleted ON projects;
CREATE TRIGGER compat_lc_project_deleted
    AFTER DELETE ON projects
    FOR EACH ROW EXECUTE FUNCTION compat_lc_project_deleted();
