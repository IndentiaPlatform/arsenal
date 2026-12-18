---
title: Import a model
description: Synchronize a model at a pinned revision from an approved source into an Arsenal repository.
order: 1
---

# Import a model

Administrators import models on **Model hub** (`/admin/models`). Arsenal copies every file of the model at one exact commit and keeps it private until somebody releases it.

This page applies to the native backend only.

## Before you start

The server operator decides which sources you may import from. If none is set up, the card says **Configure ARSENAL_MODEL_SOURCES to enable imports.** and you cannot start a sync. Ask your operator, or see [Operations](/docs/operations/index).

Credentials for a source stay on the server. The card shows per source whether it uses a **Server token** or **Anonymous access**.

Use a dedicated repository for models, with explicit grants. Anyone with `read` on it can download released models; anyone with `write` can also attach evidence and upload new model files.

## Start a sync

1. Open **Model hub**. The card **Synchronize a model** is at the top.
2. Choose the **Source endpoint**.
3. Enter the **Model** as `team/model`.
4. Enter the **Revision**: a branch, a tag or a full 40-character commit hash in lowercase. The default is `main`.
5. Enter the **Arsenal repository** key. The default is `models`.
6. Choose **Start sync**.

Arsenal resolves the revision to one commit at the start. Later changes to the branch at the source do not affect this import.

## Follow progress

The status line shows the state, the model, the number of files done and the bytes copied. States are **running**, **publishing**, **completed**, **failed** and **cancelled**.

- **Cancel sync** stops a running import at its next checkpoint.
- When the import is **completed**, choose **Review snapshot** to open it. See [Review and release](/docs/models/reviewing-and-releasing).
- If the import fails, the error is shown next to the state. Nothing from a failed import can be reviewed or downloaded.

The import keeps running on the server if you leave the page. An interrupted transfer, for example after a restart, needs a new sync.

## What Arsenal checks during import

- Every file is checked against the digest the source gives for it. A mismatch fails the import.
- Missing or unsupported files fail the whole import. Arsenal only imports data files, never code or pickle files. See [Metadata, checks and evaluations](/docs/models/metadata-and-evaluations).
- Importing the same model and commit again verifies the stored files and keeps the release state. A different file list for an existing commit is refused.

## Limits

| Limit | Value |
|---|---|
| Files per snapshot | 4096 |
| Size per snapshot | 512 GiB |
| Duration per import | 6 hours |
| Concurrent file transfers | 3 per server process |

> **Note:** Scheduled imports and two-way Git replication of models are run by an operator tool on the server, not from the web app. See [Operations](/docs/operations/index).
