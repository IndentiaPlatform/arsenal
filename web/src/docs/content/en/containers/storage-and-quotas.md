---
title: Storage and quotas
description: How Arsenal counts container storage, how the organization quota works and why deleting tags frees no space.
order: 10
---

# Storage and quotas

Container content is stored by digest in one storage location of the Arsenal server. Each layer, config and manifest is stored once, however many tags, repositories or organizations use it.

## How usage is counted

- **Repository storage** is the total size of all layers, configs and manifests the repository holds, tagged or not.
- **Organization storage** is the total size of all distinct content across its repositories. Content shared by two repositories, for example after a copy or a mirror sync, counts once.
- Archived repositories and untagged images count in full.

Owners see the organization's storage and quota on [Organizations](/organizations) and in the organization **Settings**. Every repository list shows the storage per repository.

## Set a quota

1. Open the organization and select **Settings**.
2. Enter the **Storage quota in MiB**. `0` means no limit.
3. Select **Save**.

The quota covers everything the organization stores, including archived repositories and images without tags.

## When the quota is reached

Arsenal checks the quota on every change to the organization. Once usage would go above the quota:

- pushes fail with `507` and the web app shows "Storage quota exceeded.",
- a single layer larger than the whole quota is refused during upload with `413`,
- other changes to the organization are refused with the same message.

Pulls keep working.

You cannot set a quota below the current usage; the save is refused.

> **Warning:** Deleting tags, pruning and archiving do not lower usage. When an organization is full, an owner or system administrator has to raise the quota.

## Retention removes tags, not data

Retention (**Recent tags to keep**), tag expiry and tag deletion only remove tags. The images and layers stay in the repository:

- you can still pull them by digest,
- they still count towards storage,
- they remain visible on the **Images** tab.

Arsenal has no garbage collection for container content, and you cannot delete an image or a layer. Plan quotas with that in mind.

## Other limits

| Item | Limit |
| --- | --- |
| One layer or blob | 1 GiB |
| One manifest | 4 MiB |
| Build source file | 32 MiB |
| Metadata of one organization (repositories, tags, history, builds) | 8 MiB |

Metadata includes the full tag history and the build logs of every repository. A very busy organization can reach the metadata limit; changes are then refused with `413`. Splitting work over several organizations avoids that.
