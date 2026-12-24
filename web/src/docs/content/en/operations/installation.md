---
title: Installation
description: Build, package and start Arsenal on IndentiaDB, with the web client behind a reverse proxy.
order: 2
---

# Installation

This page installs the IndentiaDB runtime. You need:

- an IndentiaDB endpoint that serves `/sparql` and `/update`, with a tenant-scoped bearer token;
- a Linux or macOS host with a private disk directory for file bytes;
- Node.js 22 or newer for the worker and the operator CLI;
- a reverse proxy that terminates TLS, for example nginx;
- to build from source: the Rust toolchain pinned in `rust-toolchain.toml`, and pnpm for the web client.

> **Note:** Building the web client from source currently needs a prebuilt checkout of the private `@indentia/ui` design library next to the repository. The resulting bundle has no such dependency.

## 1. Build and package the server

```sh
cargo build --locked --release -p arsenal-indentiadb
sh registry/package-native.sh > arsenal-indentiadb.tar.gz
```

The package contains `bin/arsenal-indentiadb`, the operator CLI and worker scripts under `registry/`, the report queries, an example inventory and the licence files. Set `ARSENAL_NATIVE_BIN` if your binary is not in `target/release`. The package is built for the current platform.

Copy the archive to the server, check its SHA-256 against the one you computed at build time, and extract it into an empty directory.

## 2. Build the web client

```sh
cd web
pnpm install --frozen-lockfile
pnpm bundle
shasum -a 256 -c arsenal-web.tar.gz.sha256
```

`arsenal-web.tar.gz` contains only `index.html` and `assets/`. Extract it into the web root of your reverse proxy.

## 3. Prepare the environment

Set at least these variables for the API, the worker and the CLI. Inject the token through your secret manager; never write it in a file in the repository.

```sh
export ARSENAL_TENANT=acme
export INDENTIADB_URL=https://indentiadb.example.org
export ARSENAL_BLOB_ROOT=/srv/arsenal/blobs
# INDENTIADB_TOKEN comes from the secret manager
```

For an existing catalog imported from the legacy backend, also set `ARSENAL_CATALOG` to its verified revision. The complete list is in [Configuration](/docs/operations/configuration).

## 4. Create the first administrator

Generate a random key of at least 32 bytes as unpadded base64url and pass it only to this command as `ARSENAL_ACCOUNT_KEY`:

```sh
node registry/cli.mjs account admin operator
```

Keep `ARSENAL_ACCOUNT_KEY` out of the API and worker environments. More accounts: [Accounts and grants](/docs/administration/accounts-and-access).

## 5. Start the API and the worker

Run them as separate long-lived services, for example with systemd:

```sh
./bin/arsenal-indentiadb
node registry/cli.mjs worker
```

The API prints `Arsenal IndentiaDB listening on http://127.0.0.1:8080` and listens on loopback only. The standalone API shuts down gracefully on SIGINT (Ctrl+C); configure your service manager to stop it with SIGINT. The worker finishes its current job on SIGINT or SIGTERM.

## 6. Put the reverse proxy in front

Serve the web client and proxy the API paths on one HTTPS origin, and set `AK_EXTERNAL_URL` to that origin when you use OIDC or model uploads. Follow [TLS and reverse proxy](/docs/operations/tls-and-reverse-proxy).

## 7. Check the installation

1. `curl -fsS http://127.0.0.1:8080/readyz` on the server returns `200`.
2. Open the public URL, sign in with `operator` and the key, and check **My access**: it should say **Administrator**.
3. Upload a small file on **Artifacts** and see it appear as `unscanned`.
4. Queue an integrity job on **Jobs** and see the worker complete it.

## Other ways to run it

| Option | Notes |
| --- | --- |
| Combined `arsenal` binary | Set `ARSENAL_RUNTIME=indentiadb`. Same native service, same variables. |
| Container image `ghcr.io/indentiaplatform/arsenal-backend` | Contains the combined `arsenal` binary. Set `ARSENAL_RUNTIME=indentiadb`. Because the native service binds to loopback, the reverse proxy must share the container's network namespace, for example as a sidecar in the same pod. The image has no Node.js, so run the worker and CLI elsewhere. |
| Node.js-only API | `node registry/cli.mjs serve` from the smaller `sh registry/package.sh` bundle. Bearer authentication only, for installations without the Rust binary. |

Use the [Arsenal Helm chart](https://github.com/IndentiaPlatform/arsenal/tree/main/charts/arsenal) to run the native or full runtime on Kubernetes. The chart can also create the repositories, groups, permissions and replication from its values. For local evaluation with Docker Compose, set `ARSENAL_RUNTIME=indentiadb` and provision the first native administrator with the CLI.
