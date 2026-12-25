---
title: Repositories
description: Local, remote, virtual and federated repositories, repository keys, package types and the trash can.
order: 3
---

# Repositories

A repository is a named container for files of one package type, such as Maven, npm or Docker. Clients point at a repository; the web app browses it as a folder tree.

## Repository keys

Every repository has a **key**, such as `libs-release-local`. The key appears in URLs and client configuration and cannot contain spaces. On the compatibility backend a key is at most 64 characters of letters, digits, `.`, `_` and `-`, and a remote repository's key cannot end in `-cache`.

## Repository classes

On the compatibility backend every repository has a class. The [Artifacts](/artifacts) page can filter on it with **Class**.

| Class | What it does | Can you upload to it? |
|---|---|---|
| **Local** | Stores what you upload. | Yes, with deploy permission. |
| **Remote** | A caching proxy of an upstream registry, such as Maven Central or the npm registry. Files are fetched from the upstream on first request and kept in a cache. | No. |
| **Virtual** | Combines several repositories of the same package type behind one address. Downloads look through the members in order. | Only through its **default deployment repository**, if one is set. |
| **Federated** | A local repository whose content is kept in step with members on other Arsenal servers. | Yes, like a local repository. |

### Remote repositories and their cache

The browser shows what the upstream offers next to what is already cached. Items that are not cached yet carry **(not cached)**; the details pane says *Not cached yet. The first download fetches it from the upstream.* Cached files can be copied out of the cache or removed from it, but a remote repository itself never takes uploads.

### Virtual repositories

A virtual repository includes repositories of its own package type; a **Generic** virtual repository can include any type. It may include other virtual repositories, as long as that does not create a loop. Properties of items seen through a virtual repository are read-only; change them in the repository that stores the item.

## Package types

The package type decides how clients talk to the repository and how Arsenal reads its files. The web app can create repositories of these types:

Maven, Gradle, npm, PyPI, Docker / OCI, Helm, Go, Cargo, NuGet, Terraform, Debian, RPM, Conda, CRAN, RubyGems, Conan, Ansible, Chef and Generic.

The compatibility backend serves more formats than the web app can create; those repositories are created through the API by an administrator. See [Package formats and clients](/docs/artifacts/package-formats).

## The trash can

When the trash can is switched on, items deleted from local repositories are kept in a special source called **Trash can** at the bottom of the repository list. From there you can restore them or delete them permanently. Administrators can empty it when the server supports that. If the trash can is off, the browser says *The trash can is not enabled on this server.*

## Repositories on the native backend

The native backend has no repository classes. A repository is a key that files are stored under and that access rights refer to, such as `libs` or `models`. Your operator grants each account `read`, `write` and `delete` per repository key. There are no remote or virtual repositories and no trash can.

## Who creates repositories

Administrators create and edit repositories under [Repositories](/admin/repositories). See [Administration](/docs/administration/index).
