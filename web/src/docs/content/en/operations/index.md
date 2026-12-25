---
title: Operations
description: How to install, configure, secure, back up and upgrade an Arsenal instance.
order: 0
---

# Operations

This section is for the people who install and run Arsenal. It describes the **IndentiaDB runtime**, the current Arsenal server. Where the older legacy compatibility backend (PostgreSQL) differs, that is marked.

## What you run

An Arsenal installation on IndentiaDB has four parts:

| Part | What it does |
| --- | --- |
| Web client | A static single-page application (`index.html` plus `assets/`), served by your web server. |
| Native API | The Rust binary `arsenal-indentiadb`. It answers the web client, file transfers, the OCI registry under `/v2/` and the Hugging Face-compatible model API. |
| Worker | `node registry/cli.mjs worker`. It runs queued jobs: integrity checks, inventory publication, reports and imported scans. |
| IndentiaDB | Stores accounts, grants, sessions, jobs, file and container metadata and the supply chain graphs, through SPARQL. |

File bytes live in a private directory on disk. Model files can live in SeaweedFS instead. PostgreSQL and OpenSearch are not used.

## Pages in this section

- [Architecture](/docs/operations/architecture): what runs where and how requests flow.
- [Installation](/docs/operations/installation): build, package and start Arsenal.
- [Configuration](/docs/operations/configuration): every environment variable with its default.
- [TLS and reverse proxy](/docs/operations/tls-and-reverse-proxy): the same-origin HTTPS front that Arsenal requires.
- [OIDC setup](/docs/operations/oidc-setup): connect ZITADEL, Keycloak or another issuer.
- [Storage and backup](/docs/operations/storage-and-backup): where data lives, how to back it up and restore it.
- [Upgrades and migration](/docs/operations/upgrades): upgrade the runtime and move from the legacy backend.
- [Air-gapped use](/docs/operations/air-gapped): run without internet access.
- [Health checks and logs](/docs/operations/health-and-logs): probes and where to find logs.
- [Local development and tests](/docs/operations/development-and-testing): the local harness and the test tiers.
