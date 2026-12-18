---
title: Air-gapped use
description: What the IndentiaDB runtime needs from the network, and how to run it without internet access.
order: 8
---

# Air-gapped use

The IndentiaDB runtime needs no internet access of its own. It talks to IndentiaDB, the local blob directory and, only when you configure them, an OpenID Connect issuer and model sources.

## What runs without a network

- **The web client.** The bundle is static. It loads no fonts, scripts or styles from a CDN.
- **The API.** It needs IndentiaDB and the blob directory. There is no PostgreSQL, search cluster or message broker.
- **Workers.** File jobs and reports read IndentiaDB and the blob directory only.
- **OCI clients.** `docker`, `podman` and other clients push and pull through `/v2/` on your own host name.

## Outbound connections

| Connection | When | What to provide offline |
| --- | --- | --- |
| IndentiaDB (`INDENTIADB_URL`) | Always | A reachable IndentiaDB endpoint inside the isolated network. |
| OIDC issuer (`OIDC_ISSUER`) | When single sign-on is set | An issuer inside the network. Discovery, keys and token exchange are fetched at sign-in. |
| Model sources (`ARSENAL_MODEL_SOURCES`) | When you import models | An internal Hugging Face–compatible source, and its `cdn` origins if it redirects downloads. Leave the list empty to disable imports. |
| SeaweedFS (`ARSENAL_MODEL_STORAGE=seaweedfs`) | When model files are stored there | An internal SeaweedFS S3 endpoint (`ARSENAL_SEAWEEDFS_ENDPOINT`), HTTPS unless on loopback. |

The IndentiaDB client, the OIDC client and the model fetcher ignore system proxy variables, so outbound calls go straight to the configured host. Use network egress rules to limit what the process may reach.

> **Note:** Without an OIDC issuer, people sign in with account keys only. Single sign-on needs a reachable issuer.

## Bring models in

You cannot import from a public model hub without a route to it. Two options:

- Run an internal Hugging Face–compatible source and add it to `ARSENAL_MODEL_SOURCES`.
- Upload model files with a Hugging Face client to a model repository on Arsenal (`/huggingface/{repository}/...`). See [Models](/docs/models/index).

## Vulnerability scans

Imported scan jobs from the legacy backend run Trivy offline. Set absolute paths in `ARSENAL_TRIVY_BIN` and `ARSENAL_TRIVY_CACHE`, and fill the cache with a current offline database before you start the worker. The worker runs Trivy with `--offline-scan` and `--skip-db-update`, so it never downloads the database. Check how fresh the database is yourself.

## Build and update

You build Arsenal on a machine with access to its dependencies, then carry the package across. The public source build also needs the private `@indentia/ui` package. Verify the package checksum on the other side before you install it (see [Installation](/docs/operations/installation)).

## Legacy compatibility backend

The repository file `docs/air-gapped.md` describes disconnected operation for the legacy backend (PostgreSQL, upstream proxies and replication). It does not apply to the IndentiaDB runtime.
