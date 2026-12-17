-- Nexus maven2 row-less files (PLAN-nexus N6.2, REQ-NEXUS-FMT-A-040).
--
-- The native maven upload stores `maven-metadata.xml` and the checksum
-- sidecars without an `artifacts` row, so nothing records that a client
-- uploaded them or when. Nexus serves a hosted metadata document with a
-- `Last-Modified` of its upload and answers 404 for a `.sha256`/`.sha512`
-- the client never uploaded (a hosted repository synthesises neither).
-- One row per such file written through `/repository/<r>/...`.
CREATE TABLE IF NOT EXISTS nexus_maven_files (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    path          TEXT NOT NULL,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, path)
);
