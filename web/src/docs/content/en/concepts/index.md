---
title: Concepts
description: The ideas behind Arsenal, from repositories and packages to projects, permissions and storage.
order: 0
---

# Concepts

These pages explain the terms you meet in Arsenal and how they relate. They describe behaviour, not configuration; for setup steps see [Administration](/docs/administration/index).

| Page | What it covers |
|---|---|
| [Backends and storage](/docs/concepts/backends-and-storage) | The native IndentiaDB backend and the compatibility backend, and where your data ends up. |
| [Tenants and projects](/docs/concepts/tenants-and-projects) | How an installation is divided, and what the project scope does. |
| [Repositories](/docs/concepts/repositories) | Local, remote, virtual and federated repositories, and the trash can. |
| [Packages, artifacts and versions](/docs/concepts/packages-and-artifacts) | Files versus packages versus versions. |
| [Permissions](/docs/concepts/permissions) | Who may read, upload, delete and manage what. |
| [Environments and lifecycle](/docs/concepts/environments-and-lifecycle) | Environments, stages and the order releases move through. |

## The short version

- A **repository** holds files. Some store what you upload, some cache an upstream registry, some combine others.
- Each stored file is an **artifact**, with a path, checksums and properties.
- Arsenal groups the files of a package format into **packages** and their **versions**.
- **Permissions** decide who may read, upload, delete or manage each repository.
- On the compatibility backend, **projects** bundle repositories, members and storage; **environments** and **stages** describe where releases go.
- On the native backend, an installation serves one **tenant**; access is set per repository for each account.

See the [Glossary](/docs/reference/glossary) for short definitions.
