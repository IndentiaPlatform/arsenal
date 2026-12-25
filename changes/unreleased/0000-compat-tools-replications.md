---
section: Added
issues: [#0000]
---
- **Replication configuration through `/artifactory/api/replications`** (#0000). `jf rt replication-create`/`replication-delete` and the Terraform `local_repository_single_replication`, `local_repository_multi_replication` and `remote_repository_replication` resources (including the deprecated push/pull ones) failed because the API was missing. A local repository's push targets (single, or several under `.../multiple/<repo>`) and a remote repository's pull replication are now stored, read back with defaults (`socketTimeoutMillis` 15000, a generated `replicationKey`), updated in place and deleted, optionally one target at a time with `?url=`. Passwords are encrypted at rest and never returned. Configuration only: no replication runs yet, `GET /artifactory/api/replication/<repo>` reports `never_run`, and an enabled replication is stored but not executed.
