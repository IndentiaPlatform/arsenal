---
title: Registry errors
description: The error codes OCI clients and the web app can show, and what to do about each.
order: 11
---

# Registry errors

The registry API answers errors in the OCI format: an HTTP status and a JSON body with one error code. The message is the standard text for the HTTP status.

```json
{"errors":[{"code":"DENIED","message":"Forbidden"}]}
```

Every registry response carries the header `Docker-Distribution-Api-Version: registry/2.0`.

## Error codes from the registry API

| HTTP | Code | Common causes | What to do |
| --- | --- | --- | --- |
| 401 | `UNAUTHORIZED` | No credentials, wrong account or key, disabled account | Log in again with a valid account key |
| 403 | `DENIED` | No access to the repository; pushing with only **Read**; repository read only, archived or a mirror destination | Ask a repository admin for access, or check the repository settings |
| 404 | `MANIFEST_UNKNOWN` | Unknown organization, repository, tag, digest, layer or upload session; expired tag; push to a repository that does not exist yet | Check the reference; create the repository first |
| 409 | `CONFLICT` | Push or change to a protected tag; the organization changed at the same moment; an upload session used by two requests at once | For protected tags ask an admin; otherwise retry |
| 400 | `DIGEST_INVALID` | Uploaded content does not match its digest; malformed digest, tag name or manifest; an index entry with the wrong size; a bad `n` value | Fix the request; repeat the upload |
| 405 | `UNKNOWN` | Delete by digest, delete of a layer, or another method the registry does not support | Delete tags in the web app |
| 413 | `UNKNOWN` | Layer over 1 GiB, layer larger than the quota, manifest over 4 MiB, labels over 64 KiB, organization metadata over 8 MiB | Make the content smaller, or split it |
| 415 | `UNKNOWN` | Manifest media type other than OCI or Docker schema 2 manifest or index | Push as OCI or Docker schema 2 |
| 416 | `UNKNOWN` | A chunk does not start where the previous one ended | Ask the upload's current offset and resume from there |
| 507 | `UNKNOWN` | Organization storage quota reached | Ask an owner to raise the quota |
| 503 | `UNKNOWN` | Database or storage temporarily unavailable | Retry later; tell your operator if it persists |

Arsenal uses `MANIFEST_UNKNOWN` for every "not found", also for layers and upload sessions. Clients that expect `BLOB_UNKNOWN` see the 404 status, which is what they act on.

A `401` answer includes `WWW-Authenticate: Basic realm="Arsenal"`.

## Messages in the web app

| HTTP | Message |
| --- | --- |
| 400 | Check the input. |
| 403 | Access denied or repository is read-only. |
| 404 | Account, tag or image not found. |
| 409 | Name in use, tag protected or data changed. Review and retry. |
| 507 | Storage quota exceeded. |
| other | Action failed. Try again. |

After a `409` the web app reloads the repository data, so you see the change that got in the way before you try again. See [Stale edits](/docs/containers/tag-history#stale-edits).

For error handling in the other APIs, see [API reference](/docs/reference/api).
