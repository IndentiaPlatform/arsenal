-- Property sets of the Artifactory property sets API (wave `rest`,
-- compat/PLAN-rest.md task 3.8, REQ-LATER-MISC-022, 056). `properties` is the
-- normalised create shape `[{name, predefinedValues:[{value, defaultValue}],
-- propertyType}]` in the order given. A repository names its sets in
-- `compat_repo_config.config->'propertySets'`; deleting a set removes it there.
CREATE TABLE IF NOT EXISTS compat_lt_property_sets (
    name        TEXT PRIMARY KEY,
    properties  JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
