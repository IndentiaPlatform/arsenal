---
title: Frequently asked questions
description: Short answers to common questions about using and running Arsenal.
order: 5
---

# Frequently asked questions

## Using Arsenal

### Why does a page say "Not available on this server"?

The page belongs to a feature that the IndentiaDB runtime does not provide. Choose **Back to artifacts** to return. See [Limitations](/docs/reference/limitations) for the full list.

### I uploaded a file. Why can I not download it?

A new file starts as unscanned. It becomes downloadable once it is released. Ask an administrator; the release is done with the operator CLI. See [Maintenance and cleanup](/docs/administration/maintenance-and-cleanup).

### Can I replace a file with a new version at the same path?

No. Arsenal refuses a second upload to an existing path, so a path always means the same content. Upload the new version to a new path, or delete the old file first if you have the `delete` grant.

### Which repositories can I use?

Open **My access** at `/profile`. It shows your role and the grants you have per repository. See [My access](/docs/administration/my-access).

### How do I sign in with Docker or Podman?

Use your account name as user and your account key as password:

```sh
bws run -- sh -c 'printf %s "$ARSENAL_KEY" | docker login registry.example.org -u ci-bot --password-stdin'
```

Image names are `registry.example.org/{organization}/{repository}:{tag}`. See [Containers](/docs/containers/index).

### Why was I signed out?

A browser session lasts 15 minutes and renews while you work, for up to 8 hours after sign-in. After that you sign in again. A change to your account, such as a new key or different grants, also ends your sessions.

### Single sign-on ends with "SSO sign-in failed". Why?

Most often your identity at the issuer is not bound to an Arsenal account, or that account is disabled. An administrator adds the binding on the server. Choose **Back to sign-in** to use an account key meanwhile. See [OIDC setup](/docs/operations/oidc-setup).

## Administration

### How do I give someone access?

Create an account and grants with the operator CLI on the server. The app shows access but does not edit it. See [Accounts and grants](/docs/administration/accounts-and-access).

### How do I make an existing account an administrator?

You cannot. The administrator flag is set when you create the account with `account admin`. Create a separate administrator account instead.

### Someone lost their account key. What now?

Rotate it: `node registry/cli.mjs account rotate NAME` sets the key from `ARSENAL_ACCOUNT_KEY`. Pass the new key to the person through your secret manager. See [Access tokens](/docs/administration/access-tokens).

### Does Arsenal scan container images for vulnerabilities?

Not on the IndentiaDB runtime. Tags show inventory evidence that was published for their digest. See [Supply chain](/docs/supply-chain/index).

## Running Arsenal

### `/readyz` returns 503 on a new installation. What is wrong?

Probably nothing: on a tenant without accounts `/readyz` stays at `503`. Create the first administrator with `node registry/cli.mjs account admin`. If it still fails, check that IndentiaDB is reachable. See [Health checks and logs](/docs/operations/health-and-logs).

### Where is my data?

Records live in IndentiaDB under your tenant. File content lives in the blob directory (`ARSENAL_BLOB_ROOT`), and model files in SeaweedFS when you set `ARSENAL_MODEL_STORAGE=seaweedfs`. Back up all of them. See [Storage and backup](/docs/operations/storage-and-backup).

### Why can I not reach the API from another machine?

The API listens on `127.0.0.1` only. Put a reverse proxy with TLS in front of it. See [TLS and reverse proxy](/docs/operations/tls-and-reverse-proxy).

### Which runtime does my server run?

The sidebar tells you. The IndentiaDB runtime shows the groups Registry, Containers, Operations and Identity. You can also call `GET /api/v1/auth/me`: the IndentiaDB runtime answers with `"runtime": "indentiadb"`.
