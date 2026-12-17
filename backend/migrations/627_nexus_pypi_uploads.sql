-- Nexus PyPI upload forms (PLAN-nexus N6.4, REQ-NEXUS-FMT-A-060).
--
-- A twine upload is a multipart form: the file plus `name`, `version` and
-- metadata fields (`summary`, `keywords`, ...). The native handler stores
-- the file under the normalized project name and drops the form. Nexus
-- shows the name exactly as sent in the asset's `pypi.name` and searches
-- the form fields (`/v1/search?pypi.keywords=...`, the XML-RPC `search`),
-- so the form of each uploaded artifact is kept here.
CREATE TABLE IF NOT EXISTS nexus_pypi_uploads (
    artifact_id UUID PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    form        JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
