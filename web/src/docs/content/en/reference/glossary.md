---
title: Glossary
description: Key Arsenal terms in English and Dutch, with a short explanation of each.
order: 2
---

# Glossary

Terms are listed in English, with the Dutch word the app and these docs use.

## Accounts and access

| Term | Dutch | Meaning |
| --- | --- | --- |
| Account | Account | A named identity in one tenant. People and automation both use accounts. |
| Account key | Accountsleutel | The secret of an account. You use it as password, bearer key or OCI password. Arsenal stores only a verifier. |
| Administrator | Beheerder | An account with access to every repository and to the admin screens. |
| Binding | Koppeling | The mapping from an OIDC subject to an Arsenal account, set in `ARSENAL_OIDC_BINDINGS`. |
| Grant | Recht | Permission on one repository: `read`, `write` or `delete`. |
| Issuer | Issuer | The OpenID Connect identity provider that signs people in. |
| PKCE | PKCE | Proof Key for Code Exchange. Arsenal always uses it, with S256, for single sign-on. |
| Redirect URI | Redirect-URI | The address the issuer sends the browser back to after sign-in. |
| Same origin | Dezelfde origin | A request from a page on the same scheme, host and port. Arsenal refuses changes from other origins. |
| Session | Sessie | A browser sign-in, kept in a cookie for 15 minutes and renewed for up to 8 hours. |
| Subject | Subject | The fixed ID that the issuer gives a person (`sub`). |
| Tenant | Tenant | An isolated set of data in IndentiaDB, chosen with `ARSENAL_TENANT`. |

## Files and repositories

| Term | Dutch | Meaning |
| --- | --- | --- |
| Artifact | Artefact | A stored file, package, image or model. |
| Blob directory | Blobmap | The directory on disk where Arsenal keeps file content, named by SHA-256. |
| Catalog revision | Catalogusrevisie | A fixed, imported list of files from the legacy backend, named by a hash. |
| Digest | Digest | A content hash, such as `sha256:...`. The same content always has the same digest. |
| Quarantine state | Quarantainestatus | Whether a file can be downloaded: `unscanned`, `clean`, `released`, `rejected` or `deleted`. |
| Release | Vrijgeven | Making a file or model snapshot available to downloaders. |
| Repository | Repository | A named collection of artifacts with its own grants. |
| Revoke | Intrekken | Taking back a release, so the item can no longer be downloaded. |
| SHA-256 | SHA-256 | The checksum Arsenal uses to identify and verify file content. |
| Tombstone | Verwijdermarkering | The record left behind when a file is deleted. It keeps deleted files from coming back. |

## Containers

| Term | Dutch | Meaning |
| --- | --- | --- |
| Container repository | Containerrepository | A repository for OCI images inside an organization, named `{org}/{repo}`. |
| Manifest | Manifest | The document that describes an image: its layers, config and platform. |
| Mirror | Mirror | A rule that copies tags between repositories inside the same registry. |
| OCI | OCI | Open Container Initiative, the standard for images and registries that Docker and Podman follow. |
| Organization | Organisatie | A group of container repositories with members, teams and a quota. |
| Quota | Quotum | The maximum storage for an organization. |
| Retention | Bewaarbeleid | Rules that remove old tags. The layers stay stored. |
| Tag | Tag | A name such as `1.4.2` or `latest` that points to a manifest. |
| Team | Team | A group of members in an organization that receives repository access. |
| Usage log | Gebruikslog | The list of push, pull and settings events in an organization. |

## Models

| Term | Dutch | Meaning |
| --- | --- | --- |
| Model source | Modelbron | A Hugging Face–compatible server that Arsenal imports models from. |
| Model snapshot | Modelsnapshot | One fixed revision of a model with all its files, verified by hash. |
| Evidence | Bewijs | A document attached to a snapshot or image, such as a scan result or SBOM. |

## Supply chain and jobs

| Term | Dutch | Meaning |
| --- | --- | --- |
| Inventory revision | Inventarisrevisie | A published, fixed inventory of components that the reports read. |
| Job | Taak | Background work, such as an integrity check or a report. |
| Lease | Lease | The two minutes a worker holds a job before another worker may take it. |
| Report | Rapport | An answer computed from an inventory revision, such as licenses or suppliers. |
| SBOM | SBOM | Software Bill of Materials: a list of the components inside a piece of software. |
| VEX | VEX | Vulnerability Exploitability eXchange: a statement on whether a known vulnerability affects a product. |
| Worker | Worker | The process that picks up jobs from the queue and runs them. |

## Runtime and operations

| Term | Dutch | Meaning |
| --- | --- | --- |
| IndentiaDB | IndentiaDB | The graph database that holds all Arsenal records. |
| IndentiaDB runtime | IndentiaDB-runtime | The current Arsenal server, which stores its data in IndentiaDB. |
| Legacy compatibility backend | Legacy-backend | The older server on PostgreSQL. Several screens only work there. |
| Named graph | Named graph | A separate part of IndentiaDB data. Each tenant uses its own graphs. |
| Reverse proxy | Reverse proxy | The web server in front of Arsenal that handles TLS and forwards requests. |

See also [Concepts](/docs/concepts/index).
