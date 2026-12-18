---
title: Models
description: What the model hub does, who uses which screen, and which backend supports it.
order: 0
---

# Models

Arsenal stores machine-learning models as pinned, reviewed snapshots. An administrator imports a model at an exact commit, reviews its files and metadata, and releases it. Readers then download that exact version with the usual Hugging Face tools.

## Who does what

| Role | Screen | What you can do |
|---|---|---|
| Administrator | **Model hub** (`/admin/models`) | Import models, review snapshots, release and revoke them. |
| Reader | **Model catalog** (`/models`) | See released snapshots in repositories you may read, check their files and download them. |
| Writer | **Model catalog** | Also attach evaluation report digests, and upload model files from a Hugging Face client. |

Imported snapshots stay invisible to readers until an administrator releases them.

## Which backend

The model hub is part of the native IndentiaDB backend.

On the compatibility backend, administrators still see **Model hub** in the **Registry** group under **Administration**, but the server has no model hub. The page shows **Sync unavailable** and lists nothing. There, use a Hugging Face repository instead: see [Hugging Face repositories](/docs/models/huggingface-repositories).

To tell which backend you are on, see [Backends and storage](/docs/concepts/backends-and-storage).

## Pages in this section

| Page | What it covers |
|---|---|
| [Import a model](/docs/models/importing) | Synchronize a model from an approved source into a repository. |
| [Review and release](/docs/models/reviewing-and-releasing) | Check a snapshot, then release or revoke it. |
| [Use a released model](/docs/models/consuming) | Find released models and download them. |
| [Upload from a Hugging Face client](/docs/models/uploading) | Push model files with the Hugging Face Python library. |
| [Metadata, checks and evaluations](/docs/models/metadata-and-evaluations) | What Arsenal reads from the files, the data-only check and evaluation report digests. |
| [Hugging Face repositories](/docs/models/huggingface-repositories) | Proxy and host models on the compatibility backend. |
