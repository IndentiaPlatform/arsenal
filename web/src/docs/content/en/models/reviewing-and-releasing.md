---
title: Review and release
description: Check an imported model snapshot and release it to readers, or revoke a release.
order: 2
---

# Review and release

An imported model is a snapshot: one model at one commit, with a manifest that lists every file, its size and its SHA-256. Readers see a snapshot only after an administrator releases it.

This page applies to the native backend only.

## Find the snapshot

On **Model hub**, the **Versions** card lists the snapshots in the repository typed in **Arsenal repository**. Each entry shows the model, the first 12 characters of the commit, the number of files, the size, the import time and a state:

| State | Meaning |
|---|---|
| **review** | Imported, not released. Only administrators see it. |
| **released** | Readers of the repository can see and download it. |
| **revoked** | Release withdrawn. New downloads stop. |

Choose an entry to open its review panel.

## What to check

The review panel shows:

- the model, the source endpoint and the commit;
- metadata read from the files, such as architecture, data type, quantization, license, **Weight files** and **tensor elements**;
- **Imported by** and the **Manifest SHA-256**;
- **Checks** with the check profile and the number of **evaluation reports**, followed by each attached report digest;
- **Files and checksums**, with every path, size and SHA-256;
- **Manifest JSON**, to download the complete manifest;
- the history of release and revoke decisions, with who made them and when.

Check the source, the license and whether the model suits its purpose yourself. The checks Arsenal runs only look at the file format; they do not prove a model is safe or fit for a task. See [Metadata, checks and evaluations](/docs/models/metadata-and-evaluations).

## Release a snapshot

1. Open the snapshot.
2. Choose **Release snapshot**.
3. Read the question *Make this version available to repository readers and update main?* and choose **Confirm release**, or **Cancel**.

What a release does:

- The first release of a model makes it visible to readers.
- A later release of another commit moves `main` to that commit.
- Other released commits stay available by their own commit hash.

## Revoke a release

1. Open a released snapshot.
2. Choose **Revoke snapshot**.
3. Read *Stop new downloads of this version?* and choose **Confirm revoke**.

If the revoked snapshot was the target of `main`, `main` is unavailable until you release a version again. A revoked snapshot shows **Release snapshot** again, so you can undo a revoke.

> **Note:** A revoke stops new downloads only. Copies that clients already downloaded or cached cannot be recalled.

## When two administrators decide at once

Each decision is checked against the number of decisions already made. If somebody else released or revoked the snapshot after you opened it, your decision is refused. Reopen the snapshot, check its current state and decide again.
