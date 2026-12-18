---
title: My access
description: The page where every signed-in user checks their own account, role and repository grants.
order: 4
---

# My access

Every signed-in user can open **My access** at `/profile`. On the IndentiaDB runtime you reach it from the **Identity** group in the sidebar or with the **My access** button on the **Artifacts** page.

## What the page shows

The page reads `GET /api/v1/me` and shows two panels.

| Panel | Field | Meaning |
| --- | --- | --- |
| **Account** | **User** | Your account name. You can copy it. |
| **Account** | **Role** | **Administrator** or **User**. |
| **Permissions** | one row per repository | The repository name with its actions, for example `read · write`. |

Administrators see **Full access to every repository** instead of a list. A user without grants sees **No repository grants**.

The page is read only. Ask an administrator to change your grants. The web client uses the same data to decide which actions to offer: the **Upload** form appears only when you have `write` on at least one repository, and **Delete** appears only on files in repositories where you have `delete`. The server checks every request again, so hiding a button is never the only protection.

> **Note:** Grants change immediately. If an administrator changes them while you are signed in, your current session ends and you sign in again.

## On the legacy compatibility backend

On the legacy compatibility backend `/profile` is the **Profile** page (the user menu calls it **Edit profile**). It shows:

- **Account**: **User name**, **Display name**, **E-mail** and whether you are an **Administrator**. Name and e-mail are managed by an administrator.
- **Change password**, with the server's password expiry rule shown below it.
- **Identity tokens**: create and list tokens that act as you, for clients and scripts.
- Two-factor authentication (TOTP): enable it with an authenticator app and backup codes, or disable it.

The user menu also offers **Generate token**, **Access tokens** and **Set me up** on that backend.
