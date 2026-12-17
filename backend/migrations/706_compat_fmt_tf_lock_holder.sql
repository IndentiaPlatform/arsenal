-- Terraform backend lock holder (compat formats wave, review finding 1).
--
-- The user who took a workspace lock: a state upload or a plain unlock by
-- anyone else is refused with 409, as tfe does; only `force-unlock` (which
-- needs `delete` on the repository) breaks another caller's lock. NULL for
-- an anonymous lock or one taken before this column existed.
ALTER TABLE compat_fmt_tf_workspaces ADD COLUMN IF NOT EXISTS locked_by UUID;
