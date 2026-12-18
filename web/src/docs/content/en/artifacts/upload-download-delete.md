---
title: Upload, download and delete
description: Upload files with the Deploy dialog, download files and folders, copy and move items, delete them and restore them from the trash can.
order: 2
---

# Upload, download and delete

This page covers the [Artifacts](/artifacts) browser on the compatibility backend. For the native backend see [Files on the native backend](/docs/artifacts/native-registry); for uploads from build tools see [Package formats and clients](/docs/artifacts/package-formats).

## Upload files

Uploading needs **Deploy/Cache** permission on the repository and works in **Local** and **Federated** repositories.

1. Open the repository and the folder you want to upload to.
2. Choose **Deploy…** in the details pane.
3. In **Deploy to** *repository*, check **Target folder**.
4. Set the options for the repository's package type, if offered (see below).
5. Optionally add **Properties**: **Add property**, then a name and its values separated by commas.
6. Drop files on the drop area, or click it to choose files.

Set the target and properties first: every file you drop or choose afterwards is uploaded straight away. If a field above has a problem, the drop area says **Fix the fields above before choosing files.**

Each file shows its state: **Waiting**, **Uploading…**, **Deployed**, **Deployed (content already on the server)** or **Failed**. For files of 10 KiB and more, Arsenal first asks the server whether it already has the same content; if so, the file is linked instead of uploaded again.

### Options per package type

| Option | Shown for | What it does |
|---|---|---|
| **Deploy by Maven coordinates** | Maven, Gradle | Builds the path from **Group ID**, **Artifact ID**, **Version** and **Classifier**. Leave artifact ID, version and classifier blank to take them from each file name (`name-1.0[-classifier].jar`). **Generate a POM for a jar that has none** adds a minimal POM. |
| **Use the Ansible collection layout** | Ansible | `<namespace>-<name>-<version>.tar.gz` goes to `<namespace>/<name>/<version>/`. |
| **Use the Chef cookbook layout** | Chef | `<name>-<version>.tgz` goes to `<name>/<version>/`. |
| **Deploy as a bundle** | Every type | A zip archive is unpacked into the target folder; the archive itself is not stored. Only zip files are accepted. |

## Download

- **A file**: select it and choose **Download** in the details pane, or right-click it and choose **Download**.
- **A folder**: select it and choose **Download as zip**. Arsenal builds a zip of the folder and everything under it. Folders of remote repositories cannot be downloaded this way.

Downloading needs **Read** permission. For remote repositories, the first download of an uncached file fetches it from the upstream.

## Copy and move

1. Select the file or folder.
2. Choose **Copy…** or **Move…** in the **Actions** toolbar.
3. Choose the **Target repository**. Only local and federated repositories are offered; those of the same package type come first.
4. Enter the **Target path**. A path cannot contain `.` or `..` segments.
5. Optionally tick **Suppress layout translation** to keep the path exactly as entered between repositories with different layouts.
6. Tick **Dry run** to check the operation without changing anything. The result says **Dry run: nothing was changed.**
7. Choose **Copy** or **Move**.

Folders are copied or moved with everything under them, properties included. Move is available in local and federated repositories. Copy also works for a cached file of a remote repository.

## Delete

1. Select the file or folder.
2. Choose **Delete…** and confirm with **Delete**.

Deleting needs **Delete/Overwrite** permission. A folder is deleted with everything under it. The dialog says *This cannot be undone here*: when the trash can is switched on the item goes there, otherwise it is gone.

Two special cases:

- **Delete versions…** on a folder with sub-folders (for example a Maven artifact folder) lets you tick the versions to delete. If some fail, the result lists them.
- **Delete tag with all architectures…** on a container tag that holds images for several architectures. Only administrators get this action; it removes every architecture of the tag.

In a remote repository, **Delete…** removes a cached file from the cache only.

## The trash can

When the trash can is switched on, deleted items from local repositories wait in **Trash can**, the last source in the browser. You see the items you may read.

- **Restore…**: put the item back at its **Original location** or at **Another location** in a local or federated repository. Folders are restored with everything under them.
- **Delete permanently…**: remove the item from the trash can for good.
- **Empty trash can…**: administrators only, and only when the server supports it.

> **Note:** The current compatibility backend does not route the call to empty the whole trash can, so **Empty trash can…** does not appear. Delete items permanently one by one instead, or let a cleanup run remove them.
