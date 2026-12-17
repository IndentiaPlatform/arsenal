-- Nexus UI sessions (wave nexus, N4.9, REQ-NEXUS-SECURITY-041/042, SYSTEM-052).
--
-- `POST /service/rapture/session` issues an opaque `NXSESSIONID` cookie whose
-- value is `id`; the Nexus auth middleware resolves it to `user_id` while the
-- session is not idle for longer than the timeout and the user is active.
-- A table (not process memory) so a session survives a restart and works
-- across replicas. `DELETE /service/rapture/session` removes the row.
CREATE TABLE IF NOT EXISTS nexus_sessions (
    id         UUID PRIMARY KEY,
    user_id    UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_seen  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_nexus_sessions_last_seen ON nexus_sessions (last_seen);
CREATE INDEX IF NOT EXISTS idx_nexus_sessions_user_id ON nexus_sessions (user_id);
