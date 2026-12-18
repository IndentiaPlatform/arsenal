---
title: Configuration
description: Every environment variable of the IndentiaDB runtime, its worker and the web build, with defaults.
order: 3
---

# Configuration

The IndentiaDB runtime is configured only through environment variables. They are read at start-up; change them and restart the process. The server refuses to start when a required value is missing or invalid, and exits with an error.

Inject secrets (tokens, client secrets, keys) through your secret manager, for example `bws run -- ...`. Never put them in the web build, a committed file or a command-line argument.

## Native API

| Variable | Default | Description |
| --- | --- | --- |
| `ARSENAL_TENANT` | required | Tenant slug: lowercase letters, digits and hyphens, up to 63 characters, not starting with a hyphen. All graphs live under `https://id.indentia.ai/sources/{tenant}/arsenal/`. |
| `INDENTIADB_URL` | required | Origin that serves `/sparql` and `/update`. Must be `https://`, or `http://` on `127.0.0.1` or `[::1]`. No user info, query or fragment. |
| `INDENTIADB_TOKEN` | required unless loopback | Tenant-scoped bearer token for IndentiaDB. Secret. |
| `ARSENAL_BLOB_ROOT` | required | Absolute path of the private directory for file bytes and temporary transfers. Created when missing. |
| `ARSENAL_CATALOG` | unset | Revision (64 lowercase hex characters) of an imported catalog. Leave unset for a new registry. Use the same value for API, worker and CLI. |
| `ARSENAL_PORT` | `8080` | Port on `127.0.0.1`. |
| `AK_EXTERNAL_URL` | unset | Public HTTPS origin, with an optional path prefix, for example `https://registry.example.org`. Required with OIDC; used to build the redirect URI and the return path after sign-in. |
| `ARSENAL_RUNTIME` | `legacy` | Only for the combined `arsenal` binary: `indentiadb` selects the native runtime. |

## OpenID Connect

OIDC is off until `ARSENAL_OIDC_BINDINGS` is set. When it is set, the variables marked required must be valid or the server does not start. See [OIDC setup](/docs/operations/oidc-setup).

| Variable | Default | Description |
| --- | --- | --- |
| `ARSENAL_OIDC_BINDINGS` | unset | JSON object: issuer URL to an object of subject to account name. Must contain the exact `OIDC_ISSUER`. |
| `OIDC_ISSUER` | required | HTTPS issuer URL, without query or fragment. |
| `OIDC_CLIENT_ID` | required | Client ID registered at the issuer. |
| `OIDC_CLIENT_SECRET` | unset | Secret of a confidential client. Secret. |
| `OIDC_PKCE_ENABLED` | unset | Must be `true` for a public client (no secret). The flow always uses PKCE S256. |
| `OIDC_TOKEN_AUTH_METHOD` | `client_secret_basic` | Or `client_secret_post`. |
| `OIDC_NAME` | `OpenID Connect` | Name on the sign-in button and the Identity providers screen. |
| `ARSENAL_OIDC_CA_FILE` | unset | PEM bundle of extra CA certificates for the issuer. |

## Models

Details in [Models](/docs/models/index).

| Variable | Default | Description |
| --- | --- | --- |
| `ARSENAL_MODEL_SOURCES` | `[]` | JSON list of approved sources: `name` (uppercase letters, digits, underscore), `endpoint` (HTTPS), optional `authenticated` and `cdn` (allowed HTTPS redirect origins). |
| `ARSENAL_MODEL_TOKEN_<NAME>` | unset | Upstream token for an `authenticated` source with that name. Secret. |
| `ARSENAL_MODEL_STORAGE` | `filesystem` | `filesystem` keeps model bytes in the blob directory; `seaweedfs` uses an S3 bucket. |
| `ARSENAL_SEAWEEDFS_ENDPOINT` | required for `seaweedfs` | S3 origin without bucket or path. HTTPS, or HTTP on loopback. |
| `ARSENAL_SEAWEEDFS_BUCKET` | required for `seaweedfs` | Bucket name. |
| `ARSENAL_SEAWEEDFS_ACCESS_KEY` | required for `seaweedfs` | Secret. A value still starting with `bws://` is rejected. |
| `ARSENAL_SEAWEEDFS_SECRET_KEY` | required for `seaweedfs` | Secret. |
| `ARSENAL_SEAWEEDFS_REGION` | `us-east-1` | Region sent to the S3 API. |
| `ARSENAL_MODEL_PUBLIC_URL` | unset | Canonical public origin, without `/huggingface`. Required for uploads from Hugging Face clients. |

## Worker and operator CLI

The worker and the CLI use `ARSENAL_TENANT`, `INDENTIADB_URL`, `INDENTIADB_TOKEN`, `ARSENAL_BLOB_ROOT` and `ARSENAL_CATALOG` like the API, plus:

| Variable | Used by | Description |
| --- | --- | --- |
| `ARSENAL_ACCOUNT_KEY` | `account admin`, `create`, `rotate`, `restore-admin` | The account key to set. Secret. Only for that one command. |
| `ARSENAL_TRIVY_BIN` | worker | Absolute path of the Trivy executable for imported offline scans. |
| `ARSENAL_TRIVY_CACHE` | worker | Absolute path of a populated offline Trivy database. |
| `ARSENAL_SOURCE_URL` | `registry/verify-downloads.mjs` | Origin of the legacy backend during migration. |
| `ARSENAL_SOURCE_TOKEN` | `registry/verify-downloads.mjs` | Read token for the legacy backend. Secret. |
| `ARSENAL_MODEL_SCHEDULES` | `registry/model-sync.mjs` | JSON list of scheduled model imports and Git replications. |
| `ARSENAL_MODEL_API` | `registry/model-sync.mjs` | Public Arsenal origin. |
| `ARSENAL_MODEL_CREDENTIAL` | `registry/model-sync.mjs` | `login:key` of a dedicated administrator. Secret. |
| `ARSENAL_MODEL_GIT_TOKEN_<NAME>` | `registry/model-sync.mjs` | Token for a private HTTPS Git remote. Secret. |
| `ARSENAL_MODEL_GIT_USER_<NAME>` | `registry/model-sync.mjs` | User for that remote, default `oauth2`. |

`ARSENAL_PORT` also applies to `node registry/cli.mjs serve`.

## Web client build

These are build-time settings of the static bundle, not runtime settings. `pnpm bundle` sets them for a standalone root deployment.

| Variable | `pnpm bundle` value | Description |
| --- | --- | --- |
| `ARSENAL_BASE_PATH` | `/` | Base path the client is served from, for example `/arsenal/`. |
| `VITE_API_BASE` | empty | Prefix for API calls when the API lives under a sub-path. |
| `VITE_STACK` | `0` | `1` builds the Stack variant with gateway sign-in (legacy backend only). |
| `VITE_MOCK` | `0` | `1` runs the browser demo with fixtures. Never for production. |
| `VITE_SHOW_UNSERVED` | `0` | `1` also shows screens whose calls the route manifest (`src/api/backend-routes.json`) marks as unserved. |
| `ARSENAL_BACKEND_URL` | — | Development server only: backend to proxy to, default `http://127.0.0.1:8080`. |

> **Note:** Anything in a `VITE_*` variable ends up in the public JavaScript bundle. Never put a secret there.

## Legacy compatibility backend

The legacy backend has its own, much larger set of variables (database, storage, scanners, SSO and more) in `backend/src/config.rs`. None of them affect the IndentiaDB runtime.
