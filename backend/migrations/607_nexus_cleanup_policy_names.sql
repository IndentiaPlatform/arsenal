-- Nexus cleanup policy names (wave nexus, N2.4 completion, REQ-NEXUS-REPOS-140).
--
-- Nexus refuses a policy name only when the exact spelling is taken: a twin
-- that differs in case is accepted, despite the "(ignoring case)" message.
-- 603 made name_lower UNIQUE; keep the column, drop the constraint.
ALTER TABLE nexus_cleanup_policies DROP CONSTRAINT IF EXISTS nexus_cleanup_policies_name_lower_key;
