---
title: Native runtime limits
description: Which features the standalone native registry provides and when to use the full runtime.
order: 12
---

# Native runtime limits

The tables apply to the standalone native runtime. The [full runtime](/docs/containers/full-registry) supports Dockerfile builds, signature enforcement and replication between sites.

The web app shows the most important items under **Not available in this runtime** on the [Builds](/container-builds) page and in repository **Settings**, so a missing control is never mistaken for a check that passed or a service that runs quietly.

## Listed in the web app

| Feature | Native runtime |
| --- | --- |
| **Dockerfile builds** | Builds package one reviewed file as a scratch layer. No Dockerfile or command runs. See [Builds](/docs/containers/builds). |
| **Build triggers** | No VCS provider, webhook or CI trigger starts a build. Start builds in the web app or through the API. |
| **Vulnerability scanning** | No scanner runs. Images show only inventory evidence that someone published for a digest. See [Supply chain](/docs/supply-chain/index). |
| **Image signing** | Signatures are stored as ordinary artifacts and never verified. |
| **Geo-replication** | Blobs live in one storage location. Mirroring copies between repositories of this registry only. |
| **Garbage collection** | Retention removes tags. Content without a tag is not cleaned up and keeps counting towards storage. |
| **External notifications** | Notifications appear in your browser only. No webhook, e-mail or chat delivery. |

## Also not available

| Feature | What exists instead |
| --- | --- |
| Deleting a repository | Archive it; see [Repositories](/docs/containers/repositories#archive-and-recover) |
| Deleting or renaming an organization | None |
| Deleting an image or layer, or a manifest by digest | Delete tags only |
| Creating repositories on first push | Create the repository in the web app first |
| Nested image names such as `org/team/app` | Names are always `<org>/<repo>` |
| Pull-through caching of external registries such as Docker Hub | Push images yourself, or mirror within an organization |
| Anonymous pulls | Every request needs an account; internal repositories are open to signed-in accounts |
| Token authentication for clients | Basic authentication with an account key |
| Robot accounts created in the web app | Service accounts created by an operator; see [Organizations, teams and members](/docs/containers/organizations#automation-and-ci-accounts) |
| Default permission rules | Organization roles apply to every repository |
| Quotas per repository | One quota per organization |
| Tag immutability by pattern, or expiry from image labels | Protect or expire individual tags |
| Cross-repository blob mounts | Clients upload the layer again; storage is shared anyway |
| Filtering referrers by artifact type | The referrers API returns all attachments |
| A full audit trail in the web app | The latest 2,000 events per organization |
| Container repositories on the legacy compatibility backend | Use the IndentiaDB runtime |

For limits that apply across Arsenal, see [Limitations](/docs/reference/limitations).
