---
title: Upgrades and migration
description: Upgrade the IndentiaDB runtime, and move a registry from the legacy backend to IndentiaDB.
order: 7
---

# Upgrades and migration

## Upgrade the IndentiaDB runtime

The native runtime has no database schema migrations; it reads and writes versioned records in IndentiaDB. An upgrade is a replacement of the binary, the worker scripts and the web bundle.

1. Build and package the new version (see [Installation](/docs/operations/installation)) and check the checksums.
2. Test it against a disposable tenant first.
3. Stop the API (SIGINT) and the workers.
4. Replace `bin/arsenal-indentiadb`, the `registry/` scripts and the web client files. Upgrade them together: the web client, API and worker are released as one version.
5. Start the API and the workers with the same environment.
6. Check `/readyz`, sign in, and compare the version in the page footer (**Arsenal v...**) with the release you installed.

Keep the previous package so you can switch back. Back up before every upgrade (see [Storage and backup](/docs/operations/storage-and-backup)).

> **Note:** Pending OIDC sign-ins are lost when the API restarts. Browser sessions survive, because they are stored in IndentiaDB.

## Move from the legacy backend

You can move a registry from the legacy compatibility backend (PostgreSQL) to IndentiaDB. This is an offline, operator-only migration with a write freeze. The source stays read only, so you can return to it.

### What moves

| Data | Tool |
| --- | --- |
| Generic files on the filesystem, with size and SHA-256 | `registry/export.sql`, optional `registry/verify-downloads.mjs`, then `node registry/cli.mjs migrate` |
| Accounts and unconditional repository grants | `registry/export-accounts.sql`, then `stage-accounts` |
| Pending scan jobs | `registry/export-jobs.sql`, then `stage-scans` |
| Job history, as read-only references | `registry/export-job-history.sql`, then `stage-history` |

### What does not move

S3-stored content, package-format metadata, policy history, replication state, other queues, global roles, conditional grants, identity provider settings, passwords, sessions and MFA enrolments. Keep the source available for any workflow you have not migrated.

### Steps in short

1. Freeze writes on the source and stop its schedulers. Wait for running scans to finish.
2. Export the catalog, accounts, scan queue and history in the same freeze, with `psql` against the source. Keep every export private (`umask 077`).
3. Optionally run `verify-downloads.mjs` with `ARSENAL_SOURCE_URL` and `ARSENAL_SOURCE_TOKEN`, to keep previously downloadable files visible.
4. Run `migrate` against a consistent snapshot of the source storage. It verifies every file and prints the catalog revision.
5. Set `ARSENAL_CATALOG` to that revision, then stage accounts, scans and history.
6. Review every account with `account show` and activate it with `account rotate`. Imported accounts start disabled and non-administrative.
7. Point clients at the new instance.

```sh
umask 077
bws run -- psql -X -qAt -v ON_ERROR_STOP=1 -f registry/export.sql > source.jsonl
catalog=$(bws run -- node registry/cli.mjs migrate source.jsonl /mnt/arsenal/storage | jq -er .revision)
bws run -- node registry/cli.mjs find "$catalog" libs demo
```

The complete procedure, including inherited group grants and scan handling, is in `docs/indentiadb.md` in the repository.

### Going back

If validation fails, keep writes frozen and route clients back to the source. Reconcile any writes made on the new instance before you switch.

## Legacy compatibility backend upgrades

The legacy backend runs numbered PostgreSQL migrations at start-up and supports rollback with `SKIP_MIGRATIONS=true`. See `docs/operations/rollback.md` in the repository. That does not apply to the IndentiaDB runtime.
