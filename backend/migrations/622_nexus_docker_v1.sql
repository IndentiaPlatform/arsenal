-- Nexus docker registry v1 API (PLAN-nexus N6.1, REQ-NEXUS-FMT-A-033).
--
-- While `docker.v1Enabled` a docker repository answers the legacy `/v1/...`
-- API. The native registry speaks v2 only, so the v1 image metadata, the
-- repository image index and the v1 tags live here. Layer bytes are kept in
-- the repository's native storage under `layer_key`.
CREATE TABLE IF NOT EXISTS nexus_docker_v1_images (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    image_id TEXT NOT NULL,
    json TEXT NOT NULL,
    parent TEXT,
    layer_key TEXT,
    layer_size BIGINT,
    -- sha256:<hex> of `json + "\n" + layer`, set when the layer is stored.
    payload_checksum TEXT,
    -- Set once the client's X-Docker-Checksum-Payload matched.
    checksum TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, image_id)
);

CREATE TABLE IF NOT EXISTS nexus_docker_v1_repos (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    namespace TEXT NOT NULL,
    name TEXT NOT NULL,
    images JSONB NOT NULL DEFAULT '[]'::jsonb,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, namespace, name)
);

CREATE TABLE IF NOT EXISTS nexus_docker_v1_tags (
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    namespace TEXT NOT NULL,
    name TEXT NOT NULL,
    tag TEXT NOT NULL,
    image_id TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (repository_id, namespace, name, tag)
);
