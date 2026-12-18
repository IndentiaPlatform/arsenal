---
title: Settings and webhooks
description: Where server settings live on the IndentiaDB runtime, and the settings and webhook screens of the legacy backend.
order: 7
---

# Settings and webhooks

## On the IndentiaDB runtime

The native runtime has no settings screen and no webhooks. Everything it needs is read from environment variables when the process starts: the tenant, the IndentiaDB connection, the blob directory, the OIDC issuer, model sources and model storage. To change a setting, change the environment and restart the server. See [Configuration](/docs/operations/configuration).

Container registry notifications appear in the browser only; no external notification is sent.

## On the legacy compatibility backend

### Settings

**Settings** at `/admin/settings` is an index of site-wide settings. A page whose server endpoints are missing shows **Not available on this server**.

| Page | Route | What you set |
| --- | --- | --- |
| **General settings** | `/admin/settings/general` | Server name and base URL, upload and download limits, folder download, the trash can, logo, a banner and a sign-in message, and a switch that stops all replication. |
| **Security settings** | `/admin/settings/security` | **Allow anonymous access**, the **Password policy**, **Password expiration** and the **User lock policy**. |
| **Mail server** | `/admin/settings/mail` | The SMTP server for notifications such as password resets and expiry warnings, with a test message. |
| **Outbound proxies** | `/admin/settings/proxies` | Proxies that remote repositories and webhooks use to reach other servers. |
| **Repository layouts** | `/admin/settings/layouts` | How paths map to organisation, module and version, with a path tester. |
| **Property sets** | `/admin/settings/property-sets` | Named groups of properties with their type and allowed values. |
| **Package settings** | `/admin/settings/packages` | Switches per package type, the Maven indexer and layout recovery. |
| **Certificates and keys** | `/admin/security/keys` | Signing keys, trusted public keys and client certificates for remote repositories. |

### Webhooks

**Webhooks** at `/admin/webhooks` call a URL of your choice when something happens, for example when an artifact is deployed or a build is uploaded.

- **New webhook** opens the editor at `/admin/webhooks/new`: choose what is sent, when and where to. An existing webhook opens at `/admin/webhooks/<key>`.
- The **Troubleshooting** tab shows the last delivery of each webhook, with **HTTP status** and **Delivered** or **Failed**. Open **All events** to see every attempt with its request, response and error.
- Deleting a webhook stops new events. Its delivery log is kept.
