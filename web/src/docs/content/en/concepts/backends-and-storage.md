---
title: Backends and storage
description: The two backends Arsenal runs on and, at user level, where your files and metadata are kept.
order: 1
---

# Backends and storage

The Arsenal web app runs against one of two backends. Your administrator chose one when the installation was set up; you cannot switch from the web app.

## The native backend on IndentiaDB

The native backend keeps all its records in IndentiaDB, a graph database. It focuses on a smaller set of features with strict controls:

- generic files per repository, found by name, path or SHA-256;
- container images (see [Containers](/docs/containers/index));
- the [model hub](/docs/models/index);
- supply-chain reports and jobs for administrators (see [Supply chain](/docs/supply-chain/index)).

### What is stored where

| Data | Where it lives |
|---|---|
| Accounts, sessions, file records, release decisions, deletion records, jobs, model versions | Records in IndentiaDB, in the graphs of your installation's tenant. |
| File contents | A private file store on the server, addressed by SHA-256. Identical content is stored once per tenant. |
| Model files | The same file store, or a SeaweedFS bucket when your operator configured one. |

### What that means for you

- **Every file is identified by its SHA-256.** Search accepts a full SHA-256, and deleting a file asks for it.
- **New files are held back.** An upload starts with status `unscanned` and cannot be downloaded until an operator releases it. Files with status `rejected` are never served.
- **Downloads are checked.** The server verifies the stored bytes against the recorded SHA-256 before it sends them.
- **Deletion leaves a record.** A deleted path cannot silently come back from an earlier import. Because content is shared, deleting one path does not remove bytes another path still uses.
- **Supply-chain inventories are immutable.** Each publication gets its own revision, derived from its content; earlier revisions stay available.

## The compatibility backend

The compatibility backend (also called the legacy backend) offers the full platform: many package formats, remote and virtual repositories, builds, release bundles, projects, AQL and the Administration section. It keeps its records in PostgreSQL and the file contents in a content-addressed object store (a file system, S3, Google Cloud Storage or Azure Blob storage). Identical content is stored once here too.

Not every compatibility feature is routed on every server. When the server does not route a call, the web app hides the feature or shows a "not available" notice.

## Which one am I on?

| You see | Backend |
|---|---|
| **Platform** and **Administration** in the left rail, an **Overview** start page | Compatibility |
| A **Registry** rail with **Artifacts**, **Model hub** or **Model catalog**, **My access** | Native |

The limitations of each backend are listed in [Known limitations](/docs/reference/limitations).
