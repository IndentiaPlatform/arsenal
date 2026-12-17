-- Release lifecycle (Artifactory-compatible `/lifecycle`, `/access/api/v2/stages`,
-- `/evidence`, `/event` APIs; compat/PLAN-lifecycle.md task 0.4).
--
-- Only what the fork has no equivalent for gets a table here. Bundle content
-- lives in native `artifacts` rows of the bundle repository that share the
-- source file's `storage_key`; projects are native `projects`; builds are
-- `compat_build_info`. Every table is prefixed `compat_lc_`.

-- Stages. `project_key` NULL is a global stage. Names are unique ignoring case
-- within their scope (global, or one project).
CREATE TABLE IF NOT EXISTS compat_lc_stages (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name        TEXT NOT NULL,
    project_key TEXT,
    category    TEXT NOT NULL CHECK (category IN ('promote', 'release')),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_lc_stages_scope_name
    ON compat_lc_stages (COALESCE(project_key, ''), lower(name));

INSERT INTO compat_lc_stages (name, project_key, category)
SELECT v.name, NULL, v.category
FROM (VALUES ('DEV', 'promote'), ('PROD', 'release')) AS v(name, category)
WHERE NOT EXISTS (
    SELECT 1 FROM compat_lc_stages s
    WHERE s.project_key IS NULL AND lower(s.name) = lower(v.name)
);

-- Lifecycle per project ('' = the global lifecycle). `promote_stages` keeps the
-- order the client gave; the release stage is always PROD and is not stored.
-- No row means the default lifecycle `[DEV] + PROD`.
CREATE TABLE IF NOT EXISTS compat_lc_lifecycles (
    project_key    TEXT PRIMARY KEY,
    promote_stages TEXT[] NOT NULL DEFAULT '{}',
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Release bundle versions. Soft-deleted versions keep their row (and their
-- artifact list) so `records/deleted` and `restore` work.
CREATE TABLE IF NOT EXISTS compat_lc_bundles (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    repository_key        TEXT NOT NULL,
    project_key           TEXT,
    name                  TEXT NOT NULL,
    version               TEXT NOT NULL,
    status                TEXT NOT NULL DEFAULT 'COMPLETED',
    release_status        TEXT NOT NULL DEFAULT 'PRE_RELEASE',
    current_stage         TEXT,
    draft                 BOOLEAN NOT NULL DEFAULT false,
    tag                   TEXT,
    source_type           TEXT,
    sources               JSONB NOT NULL DEFAULT '[]'::jsonb,
    signing_key_name      TEXT,
    release_bundle_sha256 TEXT,
    manifest              JSONB,
    created_by            TEXT NOT NULL,
    created_by_id         UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_millis        BIGINT NOT NULL,
    deleted_by            TEXT,
    deleted_at            TIMESTAMPTZ
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_compat_lc_bundles_live
    ON compat_lc_bundles (repository_key, name, version)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_compat_lc_bundles_name
    ON compat_lc_bundles (repository_key, name, created_millis DESC);

-- The files of one bundle version: where each came from and the bundle-repo
-- artifact row (`<n>/<v>/artifacts/<type>/<path>`) that shares its storage key.
CREATE TABLE IF NOT EXISTS compat_lc_bundle_artifacts (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    bundle_id             UUID NOT NULL REFERENCES compat_lc_bundles(id) ON DELETE CASCADE,
    position              INTEGER NOT NULL DEFAULT 0,
    source_repository_key TEXT NOT NULL,
    source_path           TEXT NOT NULL,
    sha256                TEXT NOT NULL,
    sha1                  TEXT,
    md5                   TEXT,
    size_bytes            BIGINT NOT NULL DEFAULT 0,
    storage_key           TEXT NOT NULL,
    content_type          TEXT,
    package_type          TEXT NOT NULL DEFAULT 'generic',
    package_name          TEXT,
    package_version       TEXT,
    properties            JSONB NOT NULL DEFAULT '{}'::jsonb,
    build_refs            JSONB NOT NULL DEFAULT '[]'::jsonb,
    bundle_artifact_id    UUID REFERENCES artifacts(id) ON DELETE SET NULL,
    UNIQUE (bundle_id, source_repository_key, source_path)
);

CREATE INDEX IF NOT EXISTS idx_compat_lc_bundle_artifacts_sha256
    ON compat_lc_bundle_artifacts (sha256);

-- Promotions of a bundle version into a stage.
CREATE TABLE IF NOT EXISTS compat_lc_promotions (
    id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    bundle_id                UUID NOT NULL REFERENCES compat_lc_bundles(id) ON DELETE CASCADE,
    environment              TEXT NOT NULL,
    source_environment       TEXT,
    operation                TEXT NOT NULL DEFAULT 'copy' CHECK (operation IN ('copy', 'move')),
    status                   TEXT NOT NULL DEFAULT 'COMPLETED',
    included_repository_keys TEXT[] NOT NULL DEFAULT '{}',
    excluded_repository_keys TEXT[] NOT NULL DEFAULT '{}',
    created_by               TEXT NOT NULL,
    created_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_millis           BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_compat_lc_promotions_bundle
    ON compat_lc_promotions (bundle_id, created_millis DESC);

CREATE INDEX IF NOT EXISTS idx_compat_lc_promotions_env
    ON compat_lc_promotions (environment);

-- The files a promotion placed. Drives the write-protection guard
-- (PUT/DELETE of a promoted path -> 409) and rollback.
CREATE TABLE IF NOT EXISTS compat_lc_promoted_files (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    promotion_id   UUID NOT NULL REFERENCES compat_lc_promotions(id) ON DELETE CASCADE,
    repository_id  UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    repository_key TEXT NOT NULL,
    path           TEXT NOT NULL,
    sha256         TEXT NOT NULL,
    artifact_id    UUID REFERENCES artifacts(id) ON DELETE SET NULL
);

CREATE INDEX IF NOT EXISTS idx_compat_lc_promoted_files_repo_path
    ON compat_lc_promoted_files (repository_id, path);

CREATE INDEX IF NOT EXISTS idx_compat_lc_promoted_files_promotion
    ON compat_lc_promoted_files (promotion_id);

-- Evidence: signed DSSE envelopes attached to a subject file. `id` is the
-- sha256 of the DSSE document. `selector` names bundle evidence
-- (`release-bundle` for the creation evidence).
CREATE TABLE IF NOT EXISTS compat_lc_evidence (
    id                     TEXT PRIMARY KEY,
    subject_repository_key TEXT NOT NULL,
    subject_path           TEXT NOT NULL,
    subject_sha256         TEXT,
    name                   TEXT NOT NULL,
    predicate_type         TEXT NOT NULL,
    predicate              JSONB NOT NULL DEFAULT '{}'::jsonb,
    dsse                   JSONB NOT NULL,
    bundle_id              UUID REFERENCES compat_lc_bundles(id) ON DELETE CASCADE,
    selector               TEXT,
    created_by             TEXT NOT NULL,
    created_at             TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_compat_lc_evidence_subject
    ON compat_lc_evidence (subject_repository_key, subject_path);

CREATE INDEX IF NOT EXISTS idx_compat_lc_evidence_bundle
    ON compat_lc_evidence (bundle_id, selector);

-- Event subscriptions (`/event/api/v1/subscriptions`). `document` is the body
-- as the client sent it, echoed back on GET.
CREATE TABLE IF NOT EXISTS compat_lc_event_subscriptions (
    key         TEXT PRIMARY KEY,
    domain      TEXT NOT NULL,
    event_types TEXT[] NOT NULL DEFAULT '{}',
    criteria    JSONB NOT NULL DEFAULT '{}'::jsonb,
    project_key TEXT,
    enabled     BOOLEAN NOT NULL DEFAULT true,
    url         TEXT,
    document    JSONB NOT NULL,
    created_by  TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
