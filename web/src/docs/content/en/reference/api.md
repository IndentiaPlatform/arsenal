---
title: HTTP API
description: The HTTP endpoints of the IndentiaDB runtime, how to authenticate, and what the errors mean.
order: 1
---

# HTTP API

This page lists the endpoints that the IndentiaDB runtime serves. The web client uses the same endpoints. Paths are relative to your Arsenal host, for example `https://registry.example.org`.

> **Note:** The legacy compatibility backend serves a much larger API, including an OpenAPI description when `ENABLE_SWAGGER` is set. Those endpoints do not exist on the IndentiaDB runtime. A call to them returns `404`.

## Authentication

| Method | How | Where it works |
| --- | --- | --- |
| Bearer key | `Authorization: Bearer name:key` with the account name and its account key. | All authenticated `/api/v1`, `/artifactory` and `/huggingface` paths. Hugging Face clients send it when you set their token to `name:key`. |
| Basic | `Authorization: Basic` with the account name as user and the account key as password. | `/v2/` only, for OCI clients such as `docker login`. |
| Session cookie | `__Host-arsenal-session`, set by sign-in. Mutating requests must come from the same origin. | The web client, and `/v2/` in the browser. |

Sign-in for scripts is rarely needed: send the bearer key with each request instead.

```sh
curl -fsS -H "Authorization: Bearer ci-bot:$ARSENAL_KEY" \
  https://registry.example.org/api/v1/me
```

Inject the key from your secret manager rather than typing it into your shell history.

### Sessions

| Endpoint | Purpose |
| --- | --- |
| `POST /api/v1/auth/login` | JSON body `{"username": "...", "password": "..."}` with the account name and account key. Sets the session cookie. Same origin only. |
| `POST /api/v1/auth/refresh` | Renews the session, up to 8 hours after sign-in. |
| `POST /api/v1/auth/logout` | Ends the session. Same origin only. |
| `GET /api/v1/auth/me` | The signed-in account: `runtime` (`indentiadb`), `id`, `username`, `is_admin`. |
| `GET /api/v1/me` | The account name, `admin`, and its repository `grants`. |

### Single sign-on

| Endpoint | Purpose |
| --- | --- |
| `GET /api/v1/auth/sso/providers` | The configured issuer, or an empty list. |
| `GET /api/v1/auth/sso/oidc/native/login` | Starts sign-in at the issuer. |
| `GET /api/v1/auth/sso/oidc/callback` | Where the issuer returns the browser. |
| `POST /api/v1/auth/sso/exchange` | Turns a one-time code into a session. Needs `X-Requested-With: XMLHttpRequest`. |

See [OIDC setup](/docs/operations/oidc-setup).

## Files

| Endpoint | Purpose | Grant |
| --- | --- | --- |
| `GET`, `HEAD /artifactory/{repo}/{path}` | Download a file. | read |
| `PUT /artifactory/{repo}/{path}` | Upload a file. Needs `Content-Length` and `X-Checksum-Sha256`. At most 1 GiB. | write |
| `DELETE /artifactory/{repo}/{path}` | Delete a file. Needs the current checksum in `X-Checksum-Sha256`. | delete |
| `GET /api/v1/repositories/{repo}/download/{path}` | Download, same as above. | read |
| `PUT /api/v1/repositories/{repo}/artifacts/{path}` | Upload, same as above. | write |

An upload never overwrites: a second upload to the same path returns `409`. A new file starts as unscanned and cannot be downloaded until it is released. A delete marks the path as deleted; after that you can upload a new file to the same path.

```sh
sum=$(sha256sum app.tar.gz | cut -d' ' -f1)
curl -fsS -X PUT -H "Authorization: Bearer ci-bot:$ARSENAL_KEY" \
  -H "X-Checksum-Sha256: $sum" --data-binary @app.tar.gz \
  https://registry.example.org/artifactory/libs/app/1.0/app.tar.gz
```

## Search

| Endpoint | Purpose |
| --- | --- |
| `GET /api/v1/search/quick?q=...` | Search by path or SHA-256. Optional `repository` and `limit` (default 10, at most 50). With `repository` the answer has `items`; without it, `results`. |
| `GET /artifactory/api/search/artifact?name=...&repos=...` | Search by file name. Send `X-Result-Detail: info` for file details. Returns `422` when the search would scan more than 4096 candidates. |

## Jobs and reports

All job endpoints need an administrator.

| Endpoint | Purpose |
| --- | --- |
| `GET /api/v1/jobs?offset=...` | The job queue and history, 25 per page, with a `more` flag. |
| `POST /api/v1/jobs` | Queue a job. Answers `202` with `{"id": "..."}`. |
| `GET /api/v1/jobs/{id}` | One job with its state, attempts and result. |
| `GET /api/v1/supply-chain` | The published inventory revisions. |
| `GET /api/v1/supply-chain/{revision}/{kind}` | A report: `applications`, `licenses`, `rejected`, `rebuilds` or `suppliers`. `issue` narrows `applications`, `rebuilds` and `suppliers`. |

A job body is one of two shapes:

```json
{ "kind": "integrity", "repository": "libs", "path": "app/1.0/app.tar.gz", "sha256": "..." }
```

```json
{ "kind": "licenses", "revision": "..." }
```

`kind` is `integrity` or `publish` for a file job, or a report kind with a 64-character `revision` and an optional `issue`. See [Jobs](/docs/administration/jobs).

## Containers

| Endpoint | Purpose |
| --- | --- |
| `GET /api/v1/containers` | Organizations, repositories, tags, teams and settings you can see. |
| `POST /api/v1/containers` | One change, named by `action`, for example `createRepo`, `tag`, `protect` or `expire`. `createOrg` needs an administrator. |
| `GET /api/v1/containers/manifest?org=...&repo=...&digest=...` | The manifest of one image. |
| `GET /api/v1/containers/evidence?org=...&repo=...&digest=...` | Inventory evidence for one image. Administrators only. |

### OCI distribution

OCI clients use `/v2/`. Repository names are `{org}/{repo}`.

| Endpoint | Purpose |
| --- | --- |
| `GET /v2/` | Version check. |
| `GET /v2/_catalog` | Repositories you can read. Paged with `n` and `last`. |
| `GET /v2/{org}/{repo}/tags/list` | Tags. |
| `GET`, `HEAD /v2/{org}/{repo}/manifests/{reference}` | A manifest by tag or digest. |
| `PUT /v2/{org}/{repo}/manifests/{reference}` | Push a manifest, at most 4 MiB. |
| `DELETE /v2/{org}/{repo}/manifests/{tag}` | Remove a tag. Deleting by digest is not supported. |
| `GET`, `HEAD /v2/{org}/{repo}/blobs/{digest}` | A layer or config blob. |
| `POST`, `PATCH`, `PUT /v2/{org}/{repo}/blobs/uploads/...` | Blob upload, resumable with `Content-Range`. A blob is at most 1 GiB. |
| `GET /v2/{org}/{repo}/referrers/{digest}` | Artifacts that refer to a manifest. |

Responses carry `Docker-Distribution-API-Version: registry/2.0`. Errors use the OCI codes `UNAUTHORIZED`, `DENIED`, `MANIFEST_UNKNOWN`, `CONFLICT` and `DIGEST_INVALID`. A push over the organization quota returns `507`. See [Containers](/docs/containers/index).

## Models

| Endpoint | Purpose | Access |
| --- | --- | --- |
| `GET /api/v1/models/sources` | Configured import sources. | administrator |
| `POST /api/v1/models/sync` | Start an import. | administrator |
| `GET`, `DELETE /api/v1/models/sync/{id}` | Import status, or cancel it. | administrator |
| `GET /api/v1/models/catalog/{repo}` | Model snapshots in a repository. | read |
| `GET /api/v1/models/snapshots/{id}` | One snapshot. `/manifest` returns its raw manifest. | read |
| `POST /api/v1/models/snapshots/{id}/decision` | Release or revoke a snapshot. | administrator |
| `POST /api/v1/models/snapshots/{id}/evidence` | Attach evidence. | write |

### Hugging Face–compatible endpoints

Hugging Face clients point their endpoint at `https://registry.example.org/huggingface/{repo}`. Arsenal serves the read paths (`api/models`, `refs`, `revision`, `tree`, `resolve`) and the upload paths (`api/repos/create`, `preupload`, `info/lfs/objects/batch`, `commit`). A commit is at most 32 MiB; large files go through one-time upload URLs under `/huggingface/{repo}/arsenal-lfs/`. See [Models](/docs/models/index).

## Health

`GET /health`, `GET /readyz` and `GET /artifactory/api/system/ping` need no sign-in. See [Health checks and logs](/docs/operations/health-and-logs).

## Status codes

| Code | Meaning |
| --- | --- |
| `400` | The request is malformed or a value is invalid. |
| `401` | No valid credentials, or the session expired. |
| `403` | Signed in, but the account lacks the grant, or the request is not from the same origin. |
| `404` | Not found, or not visible to you. |
| `409` | Conflict: the path exists, the checksum does not match, or the record changed in the meantime. |
| `411` | `Content-Length` is missing. |
| `413` | The body is too large. |
| `422` | The search or query is too broad. |
| `429` | Too many sign-ins in progress. |
| `503` | IndentiaDB is not reachable. |
| `507` | The organization quota is full. |

Every response carries `Cache-Control: private, no-store` and `X-Content-Type-Options: nosniff`.
