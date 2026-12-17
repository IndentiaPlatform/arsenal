-- apt hosted repositories as Nexus serves them (PLAN-nexus N6.8,
-- REQ-NEXUS-FMT-A-100..102).
--
-- nexus_apt_debs: the control file and digests of each stored .deb, which
-- the Nexus layer copies into the Packages index it renders. Written at
-- upload, or the first time a package that arrived another way is listed;
-- `sha256` is the artifact checksum the row was taken from, a row goes with
-- its artifact.
CREATE TABLE IF NOT EXISTS nexus_apt_debs (
    artifact_id UUID PRIMARY KEY REFERENCES artifacts(id) ON DELETE CASCADE,
    sha256      TEXT NOT NULL,
    deb         JSONB NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- nexus_apt_snapshots: `MKCOL snapshots/<id>` freezes the distribution's
-- generated files (Release, InRelease, Release.gpg, the Packages indexes)
-- byte for byte, path below `dists/`.
CREATE TABLE IF NOT EXISTS nexus_apt_snapshots (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    snapshot_id   TEXT NOT NULL,
    path          TEXT NOT NULL,
    content       BYTEA NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, snapshot_id, path)
);
