---
title: Architecture
description: What runs where in an Arsenal installation on IndentiaDB, and how a request travels through it.
order: 1
---

# Architecture

## Overview

```text
 browser, docker, huggingface_hub, curl
                  |
                HTTPS
                  |
   reverse proxy (TLS, static web client, request limits)
        |                                   |
  index.html + assets/              /api, /artifactory, /v2, /huggingface
                                            |
                              arsenal-indentiadb on 127.0.0.1:8080
                               |            |              |
                     IndentiaDB SPARQL   blob directory   SeaweedFS (optional,
                     /sparql, /update    on local disk    model files only)
                               |
                 node registry/cli.mjs worker (jobs)
                 node registry/cli.mjs (operator CLI)
```

## Components

### Web client

A React single-page application, built into static files. The same build serves both runtimes: after sign-in it calls `GET /api/v1/auth/me`, and when the answer contains `"runtime": "indentiadb"` it shows the native workspace. It needs no server-side rendering, no Node.js process and no external CDN.

### Native API

The Rust binary `arsenal-indentiadb` (crate `backend/indentiadb`). It:

- listens on **loopback only** (`127.0.0.1`), port `ARSENAL_PORT` (default `8080`);
- holds no state of its own besides pending OIDC sign-ins in memory;
- reads the caller's account from IndentiaDB on every request;
- streams uploads and downloads and verifies the SHA-256 of every file;
- runs model synchronizations from configured sources in the background, at most three at a time;
- adds `Cache-Control: private, no-store` and `X-Content-Type-Options: nosniff` to every response.

The same service is also built into the combined `arsenal` binary. Setting `ARSENAL_RUNTIME=indentiadb` selects it before any legacy configuration is loaded. The combined binary never falls back to the legacy backend if IndentiaDB is unavailable.

### Worker and operator CLI

`registry/cli.mjs` needs Node.js 22 or newer. `worker` claims queued jobs from IndentiaDB with a two-minute lease and writes the results back. The same script is the operator tool for accounts, file decisions, snapshot publication and migration imports. Several workers may run in parallel.

### IndentiaDB

The API and the worker talk to IndentiaDB over HTTP: `POST /sparql` for queries and `POST /update` for changes. All data of an installation sits in named graphs under:

```text
https://id.indentia.ai/sources/{tenant}/arsenal/
```

Every record carries a version. Writes are conditional on the version that was read, so two writers never silently overwrite each other; the loser gets `409 Conflict`.

### Storage

| Data | Location |
| --- | --- |
| File and container bytes | `ARSENAL_BLOB_ROOT/{tenant}/{first two hex characters}/{sha256}` |
| Resumable container uploads | `ARSENAL_BLOB_ROOT/{tenant}/oci-staging/` |
| Model files | The blob directory, or a SeaweedFS bucket when `ARSENAL_MODEL_STORAGE=seaweedfs` |
| Everything else | IndentiaDB |

## Authentication paths

| Caller | Credential | Checked by |
| --- | --- | --- |
| Browser | `__Host-arsenal-session` cookie, 15 minutes, renewable up to 8 hours | Session record in IndentiaDB, bound to the account version |
| Scripts and CI | `Authorization: Bearer NAME:KEY` | Key verifier on the account |
| OCI clients | HTTP Basic `NAME:KEY`, or the session cookie | Same verifier |
| OIDC sign-in | One issuer, subject bound to an existing account | See [OIDC setup](/docs/operations/oidc-setup) |

Cookie-based requests are refused when `Sec-Fetch-Site` is cross-site or the `Origin` does not equal `https://` plus the request's `Host`. That is why Arsenal must run behind a same-origin HTTPS front. See [TLS and reverse proxy](/docs/operations/tls-and-reverse-proxy).

## The legacy compatibility backend

The older backend (`backend/src`) is a different architecture: PostgreSQL as system of record, OpenSearch for search, Trivy, Grype and OpenSCAP scanners, many package-format handlers and a gRPC API. Its Docker Compose files (`docker-compose.yml` and friends) deploy that stack, not the IndentiaDB runtime. It is still the default mode of the combined `arsenal` binary. The repository's `ARCHITECTURE.md` describes it.
