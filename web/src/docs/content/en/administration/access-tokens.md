---
title: Access tokens
description: How clients authenticate with account keys on the IndentiaDB runtime, and how access tokens and their expiry work on the legacy backend.
order: 3
---

# Access tokens

## On the IndentiaDB runtime

The native runtime has no separate token type and no token screen. Scripts, CI jobs and package clients authenticate with an **account name and account key**. Create a dedicated account per integration, with only the grants it needs (see [Accounts and grants](/docs/administration/accounts-and-access)).

### How to send the key

| Surface | Credential |
| --- | --- |
| `/api/v1/...`, file transfers and search | `Authorization: Bearer NAME:KEY` |
| OCI distribution under `/v2/` | HTTP Basic with the account name as user and the key as password, for example `docker login` |
| Hugging Face client under `/huggingface/` | The key as `HF_TOKEN`, see [Models](/docs/models/index) |
| Browser | Sign in at `/login` with the account name and key; the session lives in a cookie |

### Expiry and rotation

Account keys do not expire by themselves. Plan rotation yourself:

1. Generate a new random key.
2. Run `node registry/cli.mjs account rotate NAME` with the new key in `ARSENAL_ACCOUNT_KEY`.
3. Update the client. The old key stops working immediately, and existing browser sessions of the account end.

To revoke access, run `account disable NAME`.

> **Note:** The server rejects a key shorter than 43 characters or with characters outside base64url. A disabled account or wrong key returns `401`; a missing grant returns `403`.

## On the legacy compatibility backend

### Access tokens screen

Administrators open **Access tokens** at `/admin/tokens`. Other users who open `/tokens` see their own tokens; administrators are sent to the admin list.

The list shows **Subject**, **Description**, **Scope**, **Project and role**, **Issued**, **Expires** and **Last used**. You can:

- **Generate token** with a **Token scope**: **User**, **Administrator**, **Groups** or **Project role**, plus **Expires in**, **Refreshable** and an optional **Audience**.
- Revoke one or more tokens. Clients using them are refused from the next request on.
- **Revoke a token by its value** when you only have the token itself, for example from a script.

For **Expires in** you can pick **Server default** or **Never**, among other periods. The label shows the server default, for example **Server default (never)**.

### Identity tokens on the profile

Each user can create **Identity tokens** on their profile (`/profile`). Those act as the user, with the user's permissions and the server's default lifetime.

### Expiry policy

The legacy backend can require that new API tokens expire. The policy ships disabled and applies only when a token is created; existing tokens are never expired retroactively. Administrators read and change it through `GET` and `PUT /api/v1/admin/settings/token-policy`. An operator can pin it with environment variables instead:

| Variable | Meaning |
| --- | --- |
| `API_TOKEN_EXPIRATION_REQUIRED` | `true` or `false`; setting it pins the policy and makes the API read only |
| `API_TOKEN_EXPIRATION_DAYS_MIN` | Minimum accepted expiry in days |
| `API_TOKEN_EXPIRATION_DAYS_MAX` | Maximum accepted expiry in days |
| `API_TOKEN_EXPIRATION_DAYS_DEFAULT` | Expiry applied when the request sets none, or `none` to reject such requests |
| `API_TOKEN_EXPIRATION_INCLUDE_SERVICE_ACCOUNTS` | `true` also applies the policy to service-account tokens |

Browser sign-ins on the legacy backend use short-lived access tokens; `JWT_ACCESS_TOKEN_EXPIRY_MINUTES` sets their lifetime (default 30 minutes).
