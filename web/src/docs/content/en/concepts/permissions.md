---
title: Permissions
description: How Arsenal decides who may read, upload, delete and manage content, on both backends.
order: 5
---

# Permissions

Arsenal only shows and serves what you are allowed to see. Search results, the repository list, package lists and AQL answers are all filtered by your permissions. This page explains the model; administrators set it up under [Administration](/docs/administration/index).

## Administrators

An administrator has every right on the whole installation and sees the **Administration** section (compatibility backend) or the administrator pages of the native rail. Other users who open an administrator page see **Administrators only**.

## The compatibility backend

### Permissions

A **permission** is a named rule that gives users and groups actions on resources. One permission can cover four kinds of resources:

| Resource | Limited by |
|---|---|
| **Repositories** | Repository keys, or `ANY`, `ANY LOCAL` and `ANY REMOTE`, plus include and exclude path patterns. |
| **Builds** | Build-name patterns. |
| **Release bundles** | Bundle-name patterns. |
| **Destinations** | Sites that release bundles can be distributed to. |

### Actions

| Action | Allows |
|---|---|
| **Read** | Browsing, searching and downloading. |
| **Annotate** | Changing properties. Includes **Read**. |
| **Deploy/Cache** | Uploading, and filling a remote repository's cache. Includes **Annotate** and **Read**. |
| **Delete/Overwrite** | Deleting and replacing files. Includes **Deploy/Cache**, **Annotate** and **Read**. |
| **Manage scan metadata** | Managing scan data. Includes **Read**. |
| **Manage** | Every action on the resource. |
| **Distribute** | Distributing release bundles to a destination (destinations only). |

When you tick an action in the permission editor, the actions it includes are ticked too.

### Users, groups and roles

- A **user** gets actions directly, or through the **groups** they belong to.
- A **role** is a named set of actions on repositories, builds and release bundles, per environment. Global roles are shared by every project; project roles exist only in their project.
- Project members get their actions through the roles they hold in that project, in the environments the role names.

### Checking access to an item

Administrators can open the **Effective permissions** tab in the details pane of any item in [Artifacts](/artifacts). It lists which permissions give a user or group access to that item.

## The native backend

Access is simpler:

- Each account has a list of repository grants. A grant gives `read`, `write` or `delete` on one repository key.
- An account can be an administrator, which gives access to every repository.
- The operator manages accounts and grants with the registry command-line tool. The web app shows them but does not change them.

Open [My access](/profile) to see your account, your role and your grants per repository. Without grants it says **No repository grants**.

| Grant | Lets you |
|---|---|
| `read` | Search, download released files, read the model catalog of that repository. |
| `write` | Upload files, attach evaluation reports to model versions. |
| `delete` | Delete files. |

> **Note:** On the native backend, a sign-in through an identity provider never makes you an administrator. Administrator rights come from the Arsenal account the identity is linked to.
