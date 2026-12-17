-- Gems as a Nexus rubygems repository describes them (PLAN-nexus N6.7,
-- REQ-NEXUS-FMT-A-090..095).
--
-- Nexus renders the Marshal spec indexes, the quick gemspecs, the dependency
-- API and the compact index from each gem's own metadata.gz (authors, email,
-- required Ruby/RubyGems versions, typed dependencies); the native push keeps
-- less. The Nexus layer keeps that metadata here as JSON, keyed by the .gem
-- artifact, with the gem's SHA-1 (its ETag). Rows are written at publish, or
-- the first time a gem that arrived another way is described; they go with
-- their artifact. `sha256` is the artifact checksum the row was taken from.
CREATE TABLE IF NOT EXISTS nexus_rubygems_specs (
    artifact_id UUID PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    sha256      TEXT NOT NULL,
    spec        JSONB NOT NULL,
    sha1        TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
