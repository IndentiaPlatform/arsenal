---
title: Maintenance and cleanup
description: Removing files, checking integrity and keeping storage in check on the IndentiaDB runtime, and the maintenance screens of the legacy backend.
order: 8
---

# Maintenance and cleanup

## On the IndentiaDB runtime

The native runtime has no maintenance, cleanup-policy, backup or import/export screen. The tasks below are what exists.

### Remove a file

On **Artifacts**, users with the `delete` grant see **Delete** next to a file. Confirming sends the file's current SHA-256 with the request, so you can only delete the exact version you saw. The server then marks the path as deleted (a tombstone). The path disappears from search and downloads, and an imported catalog entry for the same path cannot reappear.

> **Note:** Deleting a file does not free disk space. Files are stored once per SHA-256 digest within a tenant, and the bytes stay in the blob directory. There is no garbage collection.

### Check integrity

Queue an `integrity` job from [Jobs](/docs/administration/jobs) to verify that a stored file still matches its size and SHA-256. Downloads also verify the digest before any byte is sent; a mismatch returns `422` instead of corrupt data.

### Release or reject a file

New uploads start as `unscanned` and are not downloadable. After an independent scan and policy review, an operator records a decision with the CLI:

```sh
bws run -- node registry/cli.mjs decision released libs example/demo.bin "$digest"
bws run -- node registry/cli.mjs decision rejected libs example/demo.bin "$digest"
```

This records a decision; it does not run a scanner.

### Container repositories

Retention on a container repository removes old tags. Blobs that no tag refers to stay on disk and keep counting towards the organization quota. See [Containers](/docs/containers/index).

### Backups

Back up the tenant graphs in IndentiaDB and the blob directory together, at the same moment. See [Storage and backup](/docs/operations/storage-and-backup).

## On the legacy compatibility backend

The legacy compatibility backend has these screens under **Administration**, group **System**:

| Screen | Route | What it does |
| --- | --- | --- |
| **Maintenance** | `/admin/maintenance` | Schedules for garbage collection and cache cleanup, a **Storage quota** with a limit and a warning level, and storage work to run now, such as pruning unreferenced files and optimizing storage. |
| **Cleanup policies** | `/admin/cleanup` | Delete old packages, builds and release bundles on a schedule. Try a policy with a dry run, run it now, read what each run removed, stop all running cleanups or disable all policies. |
| **Backups** | `/admin/backups` | Scheduled full-system backups to a folder on the server. Shown only when the server supports system export. |
| **Import & export** | `/admin/import-export/repositories` | Copy repository content to or from a folder on the server. |
| **System import & export** | `/admin/import-export/system` | Export the whole system to a folder on the server, or import a full export. Shown only when the server supports it. |

Paths on these screens are folders on the server, not on your computer. **Run now** on a cleanup policy deletes everything it matches; use a dry run first.
