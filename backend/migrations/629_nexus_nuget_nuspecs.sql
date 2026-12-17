-- NuGet packages as a Nexus hosted repository describes them (PLAN-nexus N6.6,
-- REQ-NEXUS-FMT-A-080..086).
--
-- Nexus renders registrations, the catalog, V3 search and the V2 OData feed
-- from the full .nuspec of every package (title, summary, tags, URLs,
-- dependency groups, ...). The native push keeps only id, version,
-- description and authors, so the Nexus layer keeps the package's own .nuspec
-- here, keyed by the .nupkg artifact, together with the SHA-512 of the
-- package (the V2 PackageHash). Rows are written at push time, or the first
-- time a package that arrived another way (components API, native route) is
-- described; they go with their artifact. `sha256` is the artifact checksum
-- the row was taken from: a package replaced in place is described afresh.
CREATE TABLE IF NOT EXISTS nexus_nuget_nuspecs (
    artifact_id UUID PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    sha256      TEXT NOT NULL,
    nuspec      BYTEA NOT NULL,
    sha512      TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
