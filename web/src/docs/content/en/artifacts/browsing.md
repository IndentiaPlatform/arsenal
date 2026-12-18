---
title: Browsing repositories
description: Use the Artifacts page to move through repositories and folders, inspect items in the details pane and keep favourites.
order: 1
---

# Browsing repositories

[Artifacts](/artifacts) is the repository browser of the compatibility backend. It lists every repository you may read on the left, the content of the current folder in the middle and a details pane on the right.

## Find a repository

Above the browser, a filter bar narrows the repository list:

- **Filter repositories**: part of the repository key.
- **Class**: **Local**, **Remote**, **Virtual** or **Federated**.
- **Package type**: the types present on this server.

While a filter is active the bar shows, for example, *3 of 42 repositories*. **Clear filters** removes them. The repository you are browsing stays in the list even when the filter would hide it.

The header **Project scope** limits the list to the repositories of one project.

## Move through folders

Click a repository, then double-click a folder to open it, or right-click it and choose **Open**. The browser toolbar offers **Back**, **Forward**, **Up one level** and **Refresh**, a location trail you can click, and **Filter this folder** to narrow the current folder by name. Switch between **List view** and **Grid view** under **Views**. Large folders show **Load more** at the end.

The address follows you: `/artifacts/<repository>/<folder>/` for a folder, without the trailing `/` for a file. You can bookmark or share any location. The older `/repositories/...` addresses still work and open the same place.

Remote repositories show both cached content and what the upstream offers. Items not yet cached are marked **(not cached)**.

## Favourites

To pin the folder you are in, choose the star in the browser toolbar (**Add to favourites**). To pin another folder, right-click it and choose **Add to favourites**. Pinned folders appear under **Favourites** in the browser's sidebar; the star or the cross next to a favourite (**Remove from favourites**) unpins it.

> **Note:** Favourites are not saved, neither on the server nor in your browser. They are cleared when you reload the page, when a link or the browser's back button takes you to another folder, and after a copy, move or delete.

## The details pane

Select an item to see its details. The pane always starts with the **Repository** section: **Key**, **Class**, **Package type**, **Description** and, for remote repositories, **Upstream URL**. Below it:

- **Deploy…** for local and federated repositories; see [Upload, download and delete](/docs/artifacts/upload-download-delete).
- **Set me up** with the client configuration for this repository; see [Set me up](/docs/getting-started/set-me-up).
- The **Actions** toolbar for the selected file or folder.
- Tabs with the item's details.
- **Open native listing**, which opens the server's plain directory listing in a new tab.

### Tabs

| Tab | Shown for | Contents |
|---|---|---|
| **General** | Every item | **Name**, **Path** with **Copy path**, **Size**, **Created**, **Created by**, **Last modified**, **Modified by**, **Media type**, **Downloads**, **Last downloaded** and **Last downloaded by**; **Included in virtual repositories**; **Checksums**; for Maven-style files a **Dependency declaration** for the **Build tool** you choose (Maven, Gradle, Ivy, SBT). |
| **Properties** | Folders and stored files | See [Properties](/docs/artifacts/properties). |
| **PyPI info**, **Debian info**, **CRAN info**, **Chart info**, **Conda info** | Files of those formats | The package metadata the repository recorded when it indexed the file. |
| **Tag info**, **Layers**, **Labels**, **Manifest list** | Container image tags | See [Containers](/docs/containers/index). |
| **Effective permissions** | Administrators | Which permissions give a user or group access to this item. |
| **Builds** | Stored files | Builds whose latest run uploaded this file. |
| **Evidence** | Stored files outside remote caches | See [Supply chain](/docs/supply-chain/index). |

### Checksums

The **Checksums** block lists SHA-1, SHA-256 and MD5. **Checksums match** means the checksum sent on upload equals the stored file; **Checksum mismatch** means it does not. When SHA-256 is missing, administrators can choose **Calculate SHA-256**.

## The trash can

When the trash can is switched on, **Trash can** appears as the last source. It lists deleted items you may read, with **Original location**, **Deleted** and **Deleted by**. See [Upload, download and delete](/docs/artifacts/upload-download-delete).

## Empty states

| Message | Meaning |
|---|---|
| **No repositories yet** | There is no repository you may read. In a project scope: **This project has no repositories yet**. |
| **No repositories match** | The filters hide every repository. |
| **Repository … does not exist or is not visible to you.** | The address names a repository you cannot read, or that does not exist. |
| **This folder is empty** | Nothing is stored in this folder yet. |
