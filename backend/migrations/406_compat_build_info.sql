-- Build-info published through the Artifactory-compatible build API
-- (`PUT /artifactory/api/build`; PLAN phase 4, REQ-CLI-033..038).
--
-- `body` is the build-info JSON as the client sent it (with the promotion
-- `statuses` appended), and it is what `GET api/build/<name>/<number>` returns.
-- Artifactory build numbers are strings; when the number is also a 32-bit
-- integer the build is linked into the fork's own `builds` /
-- `build_artifacts` (`build_id`) so the fork's UI and APIs see it too.
CREATE TABLE IF NOT EXISTS compat_build_info (
    name       TEXT NOT NULL,
    number     TEXT NOT NULL,
    started    TIMESTAMPTZ NOT NULL,
    body       JSONB NOT NULL,
    build_id   UUID REFERENCES builds(id) ON DELETE SET NULL,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (name, number)
);

CREATE INDEX IF NOT EXISTS idx_compat_build_info_started
    ON compat_build_info (name, started DESC, created_at DESC);
