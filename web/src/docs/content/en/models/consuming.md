---
title: Use a released model
description: Find released model snapshots in the model catalog and download them with the Hugging Face tools or from the browser.
order: 3
---

# Use a released model

Readers find released models on **Model catalog** (`/models`) and download them through the Hugging Face API that Arsenal serves per repository.

This page applies to the native backend only.

## Open the model catalog

**Model catalog** is in the left rail when you are not an administrator. Choose a **Repository** from the list. The list holds every repository you may read. If you may read none, the page says **No readable repositories**.

The **Versions** card shows the released snapshots of that repository. Snapshots that are still being reviewed or that were revoked are not shown to you.

Choose a snapshot to see its details, file list and checksums. See [Review and release](/docs/models/reviewing-and-releasing) for what each part means.

## Download from the browser

Open **Files and checksums**. For a released snapshot, every file name is a download link. Compare the SHA-256 shown under each file with the file you received.

**Manifest JSON** downloads the full manifest, with the commit and every file's size and SHA-256.

## Download with the Hugging Face tools

The review panel of a released snapshot shows the exact commands. They look like this, for a repository named `models`:

```sh
export HF_ENDPOINT=https://arsenal.example.com/huggingface/models
bws run -- hf download team/model --revision 0123456789abcdef0123456789abcdef01234567
```

- `HF_ENDPOINT` is the Arsenal address plus `/huggingface/` and the repository key, without a trailing slash.
- `HF_TOKEN` must hold your Arsenal login and API key as `login:key`, not a token from another hub. Inject it from your secrets manager when the command runs, as `bws run` does above.
- Prefer the exact commit over `main`. `main` moves when an administrator releases a newer version, and becomes unavailable when its target is revoked.

Libraries built on the Hugging Face Hub library, such as `transformers`, read the same variables.

> **Note:** Arsenal serves models only. Datasets, Spaces and the Hub's search and account calls are not available.

## When a download fails

| You see | Likely cause |
|---|---|
| Not found for the model | The snapshot is not released, was revoked, or you cannot read the repository. |
| Not found for `main` | The release that `main` pointed to was revoked. Use a commit hash, or ask for a new release. |
| Unauthorized | `HF_TOKEN` is missing, wrong, or holds a token from another hub. |
