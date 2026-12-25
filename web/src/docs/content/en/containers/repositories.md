---
title: Repositories
description: Create a repository, set visibility, access, retention and read-only mode, and archive or recover it.
order: 2
---

# Repositories

A repository holds the images and tags for one image name, such as `studio/api`. Arsenal does not create repositories on the first push: create the repository in the web app before a client pushes to it.

## Create a repository

You need to be an owner of the organization.

1. Open [Container repositories](/containers) or the **Repositories** tab of an organization.
2. Select **New repository**.
3. Choose the **Organization**, enter the **Repository name** and an optional **Description**.
4. Tick **Internal read access for all signed-in accounts** if everyone who can sign in may pull from it. Leave it off for a private repository.
5. Select **Save**. The repository page opens.

Repository names follow the same rules as organization names: lowercase letters, digits, `.`, `_` and `-`, starting and ending with a letter or digit, at most 100 characters.

## Find repositories

[Container repositories](/containers) lists every repository you can see, across organizations. Use the search box (**Find repositories**) to match on name or description, and the **Filter** list:

| Filter | Shows |
| --- | --- |
| All active | Every repository that is not archived |
| Starred | Repositories you marked with the star |
| Private | Repositories that are not internal |
| Internal | Repositories every signed-in account can read |
| Archived | Archived repositories (only visible to repository admins) |

Each row shows visibility, the number of live tags, storage, a 14-day activity bar and the time of the last action.

Below the list, the page shows an activity chart for all repositories you can see. See [Activity, usage logs and notifications](/docs/containers/activity-and-logs).

### Favorites

Select the star in front of a repository to mark it as a favorite. Favorites are stored in your browser, per account. They do not follow you to another browser or device.

## The repository overview

The **Activity** tab is the start page of a repository. It shows the number of live tags, images and the storage used, the activity chart, and a **Client setup** box with commands you can copy:

```sh
podman login <registry-host>
podman pull <registry-host>/<org>/<repo>:<tag>
podman push <image> <registry-host>/<org>/<repo>:<tag>
```

The push command only appears when you can write to the repository. See [Client setup](/docs/containers/client-setup) for docker and skopeo.

## Control access

Repository admins manage access on the **Access** tab.

- **Grant account access** gives one account a role on this repository.
- **Grant team access** gives a team of this organization a role on this repository. The button appears once the organization has a team.
- **Edit** changes a role, **Revoke** removes it.

Roles are **Read**, **Write** and **Admin**. The list shows only direct grants on this repository. Organization roles and internal visibility also count; the highest role wins. See [How roles combine](/docs/containers/organizations#how-roles-combine).

## Repository settings

Repository admins change these on **Settings**:

| Setting | Effect |
| --- | --- |
| **Description** | Shown in lists and on the repository page |
| **Internal read access for all signed-in accounts** | Makes the repository readable for every signed-in account. Off means private. |
| **Read only. Block pushes and tag edits.** | Blocks pushes, tag changes, builds, restores and copies into the repository. Pulls keep working. On a mirror destination this pauses the mirror. |
| **Recent tags to keep** | Retention. See below. |

Select **Save** to apply. The badges next to the repository name show **Private** or **Internal**, plus **Read only** or **Archived** where that applies.

### Retention: recent tags to keep

**Recent tags to keep** sets how many tags the repository keeps, from 0 to 10000. `0` turns pruning off, which is the default.

When the value is above 0, Arsenal prunes on the next tag assignment: a push with a tag, a new or moved tag, a restore, a copy or a mirror sync. It then removes the oldest tags beyond the limit, ordered by last change. Protected tags and expired tags are not counted and never pruned. Changing the setting alone removes nothing.

Pruned tags show up in [Tag history](/docs/containers/tag-history) with the action **Pruned** and can be restored from there. The images stay in the repository and can still be pulled by digest. Pruning does not free storage; see [Storage and quotas](/docs/containers/storage-and-quotas).

## Archive and recover

Archiving takes a repository out of use without losing anything.

1. Open **Settings** of the repository.
2. Select **Archive repository** and confirm.

An archived repository blocks pulls and pushes. It disappears for everyone except repository admins, and its content still counts towards the organization quota.

To bring it back, choose the **Archived** filter on [Container repositories](/containers), or open the repository, and select **Recover**.

## Delete a repository

Deleting a repository is not available. Archive it instead. Individual tags can be deleted; images and their layers stay stored. See [Not available](/docs/containers/not-available).
