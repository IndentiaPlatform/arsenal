---
title: Import and export
description: Copy repository content from a folder on the server into Arsenal, and what is available for exporting it.
order: 8
---

# Import and export

**Repository import and export** (`/admin/import-export/repositories`, under **Administration**) copies repository content between Arsenal and a folder on the server. It is for administrators on the compatibility backend. The native backend has no import or export screen.

> **Note:** Every path on this screen is a folder on the Arsenal server, not on your own computer. Somebody with access to the server has to place the files there first, or collect them afterwards.

## Import into repositories

1. Open the **Import** tab.
2. In **Import from folder**, enter an absolute folder on the server, for example an earlier export. Paths with `..` are refused.
3. In **Import into**, choose one repository or **All repositories**.
   - One repository: the folder holds the content of that repository.
   - **All repositories**: the folder holds one sub-folder per repository, named by its key. Repositories without a sub-folder are left alone.
4. Optionally switch on **Include metadata** to also read properties and other metadata files from the folder.
5. Optionally switch on **Verbose log** to list every file the server handles.
6. Choose **Import** and confirm.

Files are added to the repository. A file at a path that already exists is replaced.

Only local and federated repositories of the current project scope are offered. If there are none, the screen says *There are no local or federated repositories in this scope.*

## Export a repository

The **Export** tab writes the files of a local or federated repository into a folder on the server, with options **Include metadata**, **Create .m2-compatible export** (a local Maven repository layout with checksum files) and **Verbose log**.

> **Note:** The current server does not support repository export, so the **Export** tab is not shown. To get files out, download them, or use a client of the package format. See [Upload, download and delete](/docs/artifacts/upload-download-delete).

## Follow the runs

**Imports and exports on the server** lists recent runs with their state: **Queued**, **Running**, **Finished**, **Failed** or **Canceled**. Long runs keep going on the server after you leave the page. Choose **Refresh tasks** to update the list. **Server log** shows the log the server returned for a run.

## System import and export

A full system export or import (configuration, users, groups, permissions and repositories at once) has its own screen, **System import & export**. The current server does not support it, so that screen is not available. See [Administration](/docs/administration/index).
