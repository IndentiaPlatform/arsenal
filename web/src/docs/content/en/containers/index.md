---
title: Containers
description: How the Arsenal container registry is organized and where to find each part of it.
order: 0
---

# Containers

Arsenal includes an OCI container registry. You push and pull images with standard OCI clients such as podman, docker and skopeo, and you manage organizations, repositories, tags and access in the web app.

> **Note:** The container registry exists only on the IndentiaDB runtime. On the legacy compatibility backend the container screens are not available. See [Concepts](/docs/concepts/index) for the difference between the two runtimes.

## How it is organized

The registry has two levels:

- An **organization** is a namespace, for example `studio`. It holds repositories, teams, member roles and a storage quota.
- A **repository** lives in one organization, for example `studio/api`. It holds images (manifests stored by digest), tags that point to those images, tag history, builds and settings.

An image reference therefore always has the form `<registry-host>/<org>/<repo>:<tag>` or `<registry-host>/<org>/<repo>@sha256:<digest>`. Deeper names such as `<org>/<team>/<repo>` are not supported.

Container metadata is kept per tenant and separate from generic files. The same organization and repository records serve the web app and the registry API, so a change made with a client shows up in the web app and the other way round.

## Where to find it

The **Containers** group in the sidebar has four items:

| Item | Route | What you do there |
| --- | --- | --- |
| Organizations | [/organizations](/organizations) | Create organizations, manage teams, members and quotas |
| Container repositories | [/containers](/containers) | Find repositories across all organizations you can see |
| Builds | [/container-builds](/container-builds) | Build history across all repositories you can see |
| Usage logs | [/usage-logs](/usage-logs) | Filter and export registry events |

A repository page lives at `/containers/<org>/<repo>` and has these tabs: **Activity**, **Tags**, **Images**, **Tag history**, **Builds**, **Usage logs** and **Notifications**. Organization owners also see **Mirroring**. Repository administrators also see **Access** and **Settings**.

The workspace reloads its data every 30 seconds. Use **Refresh** at the top of the page to reload it right away.

## Who can do what

| Role | Where it comes from | What it allows |
| --- | --- | --- |
| System administrator | Account flag set by an operator | Everything, in every organization. Only system administrators create organizations and start builds. |
| Organization owner | Admin role on the organization | Manage teams, members, quota, mirroring and every repository in the organization |
| Admin | Repository or organization grant | Repository settings, access, archive and recover, protect tags |
| Write | Repository or organization grant | Push, tag, move, expire, delete and restore tags, copy images in |
| Read | Grant, or an internal repository | Pull, browse tags, images, history and logs |

The highest role from your account grant, your teams and your organization role applies. See [Organizations, teams and members](/docs/containers/organizations) for the details.

## In this section

- [Organizations, teams and members](/docs/containers/organizations)
- [Repositories](/docs/containers/repositories)
- [Client setup: log in, push and pull](/docs/containers/client-setup)
- [Tags](/docs/containers/tags)
- [Images and copying](/docs/containers/images)
- [Tag history and restore](/docs/containers/tag-history)
- [Builds](/docs/containers/builds)
- [Mirroring](/docs/containers/mirroring)
- [Activity, usage logs and notifications](/docs/containers/activity-and-logs)
- [Storage and quotas](/docs/containers/storage-and-quotas)
- [Registry errors](/docs/containers/errors)
- [Not available](/docs/containers/not-available)

For published inventory and supply-chain reports on images, see [Supply chain](/docs/supply-chain/index).
