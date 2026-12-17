-- yum hosted repositories as Nexus serves them (PLAN-nexus N6.8,
-- REQ-NEXUS-FMT-A-104..107).
--
-- nexus_yum_rpms: the header fields of each stored RPM that the Nexus layer
-- renders into primary.xml, filelists.xml and other.xml and the component
-- model (name, version-release, architecture). Written at upload, or the
-- first time a package that arrived another way is listed; `sha256` is the
-- artifact checksum the row was taken from, a row goes with its artifact.
CREATE TABLE IF NOT EXISTS nexus_yum_rpms (
    artifact_id UUID PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    sha256      TEXT NOT NULL,
    rpm         JSONB NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
