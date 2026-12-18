---
title: Storage and backup
description: Where the IndentiaDB runtime keeps its data, how much space it needs, and how to back it up and restore it.
order: 6
---

# Storage and backup

## Where data lives

| Data | Location | Notes |
| --- | --- | --- |
| Accounts, grants, sessions, jobs, file and container metadata, decisions, supply chain graphs, model manifests | IndentiaDB, named graphs under `https://id.indentia.ai/sources/{tenant}/arsenal/` | Every record is versioned. |
| File and container image bytes | `ARSENAL_BLOB_ROOT/{tenant}/{aa}/{sha256}` | Content-addressed: the same bytes are stored once per tenant. |
| Container uploads in progress | `ARSENAL_BLOB_ROOT/{tenant}/oci-staging/` | Moved to the content-addressed location after the digest checks out. |
| Model files | The blob directory, or a SeaweedFS bucket under `tenants/{tenant}/models/sha256/...` | See [Models](/docs/models/index). |
| Pending OIDC sign-ins | Memory of the API process | Lost on restart; users start again. |

Keep `ARSENAL_BLOB_ROOT` private to the service account that runs Arsenal: create it yourself with mode `0700` before the first start. The API creates a missing directory with default permissions.

## Space

- Every upload is first written to a temporary file in the blob directory, and every download first copies the file to a temporary file there while checking the digest. Reserve free space for one extra copy per concurrent transfer.
- Deleting a file or a container tag does not free space. Deduplicated bytes stay, and there is no garbage collection.
- Container organizations can have a quota; uploads past it are refused.

## Back up

Back up these together, taken at the same moment, so metadata and bytes match:

1. the tenant's named graphs in IndentiaDB (use IndentiaDB's own backup tooling);
2. the complete `ARSENAL_BLOB_ROOT` directory;
3. the SeaweedFS bucket, when you use it for models;
4. your configuration: environment variables, bindings, model sources and the secrets in your secret manager.

The simplest consistent method is to stop the API and workers, take the backups, and start them again. Arsenal has no built-in backup job on this runtime.

> **Note:** A backup of the database without the blob directory, or the other way round, gives files whose metadata points at missing bytes. Downloads of such files fail with an integrity error instead of returning wrong data.

## Restore

1. Stop the API and the workers.
2. Restore the IndentiaDB graphs and the blob directory (and the bucket) from the same backup set.
3. Start with the same `ARSENAL_TENANT` and `ARSENAL_CATALOG` as before.
4. Check `/readyz`, sign in, and download a known file.

Keep the deletion markers (tombstones) when restoring a catalog. Without them, files that were deleted after an import can reappear from the imported catalog.

Browser sessions are part of the backup. After a restore to an older state, sessions issued after the backup are gone and users sign in again.

## Legacy compatibility backend

The legacy backend stores metadata in PostgreSQL and bytes in its own storage backends (filesystem, S3, GCS, Azure). It has backup schedules and system export in the web client (**Backups**, **System import & export**). Those do not cover the IndentiaDB runtime.
