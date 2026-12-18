---
title: Administration
description: What administrators manage in Arsenal, in the web client and on the server.
order: 0
---

# Administration

This section is for people who run an Arsenal instance: they connect sign-in, give people access, follow background jobs and keep an eye on the registry.

Arsenal has two server runtimes, and they offer different administration screens. The web client asks the server which runtime it talks to after you sign in, and shows only the matching screens.

| Runtime | What it is | Administration in the web client |
| --- | --- | --- |
| **IndentiaDB (native)** | The current Arsenal server. It keeps accounts, grants, sessions, jobs and metadata in IndentiaDB. | Identity providers (read only), My access, Jobs, Supply chain and Model hub. Accounts and grants are managed with the operator CLI. |
| **Legacy compatibility backend** | The older generic backend with PostgreSQL. | Full screens for users, groups, permissions, roles, tokens, webhooks, settings, maintenance, cleanup, monitoring and import/export. |

Unless a page says otherwise, it describes the IndentiaDB runtime. Parts that only exist on the legacy compatibility backend are marked as such.

## On the IndentiaDB runtime

Administrators see these items in the sidebar:

| Group | Item | Route |
| --- | --- | --- |
| Registry | Artifacts | `/` |
| Registry | Model hub | `/admin/models` |
| Operations | Supply chain | `/admin/supply-chain` |
| Operations | Jobs | `/admin/jobs` |
| Identity | Identity providers | `/admin/oidc` |
| Identity | My access | `/profile` |

The Containers group (Organizations, Container repositories, Builds, Usage logs) is described in [Containers](/docs/containers/index).

Any other URL shows **Unavailable on this server** with a link back to the artifacts. That is deliberate: the client never calls legacy APIs on this runtime.

> **Note:** On the IndentiaDB runtime, administrator rights are instance-wide. A user is either an administrator or has explicit grants per repository. There are no roles, groups or projects.

## Pages in this section

- [Identity providers](/docs/administration/identity-providers): OpenID Connect sign-in and the redirect URI.
- [Accounts and grants](/docs/administration/accounts-and-access): create accounts, set repository grants, rotate keys and disable accounts.
- [Access tokens](/docs/administration/access-tokens): account keys on IndentiaDB, access tokens and their expiry on the legacy backend.
- [My access](/docs/administration/my-access): what every user sees about their own account.
- [Jobs](/docs/administration/jobs): integrity checks, inventory publication and queued reports.
- [Monitoring and audit](/docs/administration/monitoring-and-audit): readiness, activity records and the legacy monitoring screens.
- [Settings and webhooks](/docs/administration/settings-and-webhooks): legacy system settings and webhooks.
- [Maintenance and cleanup](/docs/administration/maintenance-and-cleanup): legacy maintenance, cleanup policies, backups and import/export.

For server-side setup (environment variables, TLS, backups) see [Operations](/docs/operations/index).
