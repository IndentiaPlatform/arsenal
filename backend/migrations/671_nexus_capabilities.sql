-- Nexus capabilities (wave nexus, N5.6, REQ-NEXUS-SYSTEM-015, 016, 017, 040..042).
--
-- `/service/rest/v1/capabilities` stores its capabilities here. `properties`
-- is the string map the client sent (secrets included; the API masks them
-- on read). A fresh install carries the six capabilities Nexus adds itself;
-- they are seeded once, with the oracle's "Automatically added on <date>"
-- note.
CREATE TABLE IF NOT EXISTS nexus_capabilities (
    id          TEXT PRIMARY KEY,
    type        TEXT NOT NULL,
    enabled     BOOLEAN NOT NULL DEFAULT TRUE,
    notes       TEXT,
    properties  JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_nexus_capabilities_type ON nexus_capabilities (type);

INSERT INTO nexus_capabilities (id, type, enabled, notes, properties, created_at)
SELECT gen_random_uuid()::text, seed.type, TRUE,
       'Automatically added on '
           || to_char(NOW() AT TIME ZONE 'UTC', 'Dy Mon DD HH24:MI:SS "GMT" YYYY'),
       seed.properties::jsonb, NOW() + seed.ord * INTERVAL '1 millisecond'
FROM (VALUES
    (1, 'http.forwarded', '{}'),
    (2, 'node.identity', '{}'),
    (3, 'scheduling.scheduler', '{}'),
    (4, 'audit', '{}'),
    (5, 'OutreachManagementCapability',
        '{"baseUrl":"https://links.sonatype.com/products/nexus/outreach","alwaysRemote":"false"}'),
    (6, 'rapture.settings',
        '{"longRequestTimeout":"180","debugAllowed":"true","statusIntervalAnonymous":"60","statusIntervalAuthenticated":"5","sessionTimeout":"30","title":"Sonatype Nexus Repository","requestTimeout":"60"}')
) AS seed(ord, type, properties)
WHERE NOT EXISTS (SELECT 1 FROM nexus_capabilities c WHERE c.type = seed.type);
