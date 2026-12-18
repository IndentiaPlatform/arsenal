---
title: Limitations
description: What the IndentiaDB runtime does not do today, so you can plan around it.
order: 3
---

# Limitations

This page lists what Arsenal does not provide on the IndentiaDB runtime. Some of it exists on the legacy compatibility backend; that is noted where it applies. A screen that needs a missing feature shows **Not available on this server** instead of pretending to work.

## Packages and files

- **Generic files only.** The IndentiaDB runtime stores files by path. It has no format-specific package indexes, version views or dependency graphs for formats such as Maven, npm or PyPI.
- **No archive browser, property editor, copy, move or trash restore.**
- **Files up to 1 GiB** per upload.
- **No overwrite.** A second upload to an existing path is refused. Delete the file first.
- **Manual release and rejection of files use the CLI** (`node registry/cli.mjs decision`). There is no button for it.
- **No advanced queries.** Search covers file names, paths and SHA-256. There are no AQL, GAVC, archive, date or property queries.
- **No repository configuration editors.** Local, proxy, virtual and federated repositories, replication and site pairing need the legacy backend.

## Containers

- **No Dockerfile builds.** A build packages one reviewed file as a single layer. No Dockerfile, shell or user command runs.
- **No build triggers.** No VCS, webhook or CI event starts a build.
- **No vulnerability scanner for images.** Tags show only inventory evidence published for a digest.
- **Signatures are stored, not verified.** They are kept as ordinary artifacts.
- **No geo-replication.** Blobs live in one storage location. Mirroring copies between repositories of the same registry.
- **No garbage collection.** Retention removes tags. Layers that nothing refers to stay stored and count towards the quota.
- **Notifications appear in the browser only.** Nothing is sent by mail or webhook.
- **Manifests can only be deleted by tag**, not by digest.

## Models

- **Imports and uploads only.** There is no console for datasets, MCP servers, training, experiments, serving or inference.
- **Model sources and tokens are server configuration.** You cannot add a source in the app.
- **No scheduling screen.** Scheduled imports are configured on the server.

## Accounts and sign-in

- **No user, role, group or token editor in the app.** You manage accounts with the operator CLI. See [Accounts and grants](/docs/administration/accounts-and-access).
- **No promote or demote.** The CLI cannot turn an existing account into an administrator or back.
- **Account keys do not expire.** Rotate them yourself.
- **One OIDC issuer.** Multiple providers, group provisioning and editing providers in the app need the legacy backend.
- **MFA is set at the issuer.** Arsenal does not enrol second factors.
- **Pending sign-ins live in memory.** A restart loses sign-ins that are in progress, and more than 2048 at once are refused.
- **No projects.** Project dashboards, membership and environments need the legacy backend.

## Operations

- **Loopback only.** The API listens on `127.0.0.1`. You need a reverse proxy for TLS and remote access. See [TLS and reverse proxy](/docs/operations/tls-and-reverse-proxy).
- **No built-in rate limiting.** Apply request limits at the proxy.
- **No request logs, metrics or tracing.** Use proxy logs and the health probes.
- **No general audit trail or audit export.** Container usage logs and job history are the only activity records.
- **No lifecycle, backup or restore console.** Back up IndentiaDB and the blob directory yourself. See [Storage and backup](/docs/operations/storage-and-backup).
- **No webhooks, plugins or system settings screen.**
- **No Kubernetes or Compose manifests** for the IndentiaDB runtime. The compose files in the repository are for the legacy backend.
- **The standalone API stops on SIGINT only.** Configure your service manager to send SIGINT.
- **No device console.** Fleet enrollment and over-the-air updates need a separate device service.

## Building from source

The public source needs the private `@indentia/ui` package to install and build the web client.

## Legacy compatibility backend

Many screens in the web client were written for the legacy backend and still work there: repository configuration, scanning, policies, webhooks, backups, system settings, user and group management. On the IndentiaDB runtime they show **Not available on this server**. To move data from the legacy backend, see [Upgrades and migration](/docs/operations/upgrades).
