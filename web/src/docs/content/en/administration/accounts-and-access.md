---
title: Accounts and grants
description: Create accounts, set repository grants, rotate keys and disable accounts on the IndentiaDB runtime, and the user screens of the legacy backend.
order: 2
---

# Accounts and grants

## On the IndentiaDB runtime

The native runtime has no user, group, role or permission editor in the web client. An operator manages accounts with the Node.js operator CLI in `registry/cli.mjs`, which writes the same IndentiaDB records the server reads.

### The access model

Every account has:

| Field | Meaning |
| --- | --- |
| Name | The login. Letters, digits and `@ . _ + -`, up to 255 characters, starting with a letter, digit or underscore. |
| Active | Only active accounts can sign in or call the API. |
| Administrator | Instance-wide rights: every repository, Jobs, Supply chain, Model hub administration and organization creation. |
| Grants | A list of repositories with the actions `read`, `write` and `delete`. |
| Key verifier | A SHA-256 verifier of the account key, bound to the tenant and the login. The key itself is never stored. |

The server reads the account on every request. A change to grants, a rotation or a disable takes effect at once and invalidates existing browser sessions of that account.

### Account keys

An account signs in with a randomly generated **account key**, not a human password. Generate at least 32 random bytes and encode them as unpadded base64url (43 to 128 characters of `A-Z a-z 0-9 - _`).

The CLI reads the key from the `ARSENAL_ACCOUNT_KEY` environment variable, never from a command argument. Inject it only for the command that sets it, and keep it out of the API and worker environments.

### CLI commands

Run every command with the same `ARSENAL_TENANT`, `INDENTIADB_URL` and `INDENTIADB_TOKEN` as the server. Inject secrets through your secret manager, so they never land in a file or your shell history.

| Command | What it does |
| --- | --- |
| `node registry/cli.mjs account admin NAME` | Creates an active administrator with the key in `ARSENAL_ACCOUNT_KEY`. Use it for the first operator. |
| `node registry/cli.mjs account create NAME` | Creates an active, non-administrative account with the key in `ARSENAL_ACCOUNT_KEY` and no grants. |
| `node registry/cli.mjs account permissions NAME FILE.json` | Replaces the account's grants with the complete list in the file. |
| `node registry/cli.mjs account show NAME` | Shows status, administrator flag, grants and, for imported accounts, their source details. |
| `node registry/cli.mjs account rotate NAME` | Sets a new key from `ARSENAL_ACCOUNT_KEY` and activates the account. |
| `node registry/cli.mjs account disable NAME` | Deactivates the account and removes its key verifier. |
| `node registry/cli.mjs account restore-admin NAME` | Restores administrator rights for an imported, still inactive account that was an active administrator in the source system. |
| `node registry/cli.mjs account revoke-group NAME GROUP_UUID` | Removes the grants an imported account inherited from one source group. |

A grants file holds the entire desired set, for example:

```json
[
  { "repository": "libs", "actions": ["read", "write"] },
  { "repository": "models", "actions": ["read"] }
]
```

Omitted repositories lose their grants. An empty array `[]` removes all grants. Keep the file private.

> **Note:** The administrator flag is set when an account is created with `account admin`. There is no command to promote or demote an existing account; create a separate account instead.

### Imported accounts

When you move from the legacy backend, `stage-accounts` imports logins, source IDs and unconditional grants. Imported accounts start **disabled and non-administrative**; no old password, session, SSO link or MFA enrolment carries over. Review each account with `account show`, then issue a key with `account rotate`. See [Upgrades and migration](/docs/operations/upgrades).

### What users see

Each user can check their own status and grants at [My access](/docs/administration/my-access) (`/profile`). Organization and repository roles for container images are managed separately in the browser; see [Containers](/docs/containers/index).

## On the legacy compatibility backend

The legacy compatibility backend has full screens under **Administration**, in the group **Identity & access**:

| Screen | Route | What you can do |
| --- | --- | --- |
| **Users** | `/admin/users` | **New user**, edit, **Unlock**, **Expire password**, delete, and bulk actions such as **Unlock all users** and **Expire all passwords**. Per user: **Administrator**, **Disable UI access**, **Disable internal password** and groups. |
| **Groups** | `/admin/groups` | **New group** with members, **Add new users automatically** and **Administrator privileges**. Groups from an external realm show their source. |
| **Permissions** | `/admin/permissions` | **New permission** in steps: resources (repositories with path patterns, builds, release bundles, destinations), users, groups and a review of the effective actions. |
| **Roles** | `/admin/roles` | Predefined and custom roles: actions per resource type and per environment. Predefined roles cannot be changed. |

Old links to `/admin/identity` open the users list. Deleting a user, group, permission or role asks for confirmation and cannot be undone.
