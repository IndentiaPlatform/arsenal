---
title: Your first upload and download
description: Upload a file to a repository and download it again, on either backend.
order: 4
---

# Your first upload and download

This page walks through one upload and one download in the web app. For uploads from build tools, use [Set me up](/docs/getting-started/set-me-up) instead.

You need write access to the repository for an upload and read access for a download. If you are not sure which rights you have, see [Permissions](/docs/concepts/permissions).

## On the compatibility backend

### Upload a file

1. Open [Artifacts](/artifacts) and choose the repository in the list on the left. Uploading works in **Local** and **Federated** repositories only.
2. Open the folder you want the file in. The details pane on the right shows the repository.
3. Choose **Deploy…**. The dialog **Deploy to** *repository* opens.
4. Check **Target folder**. It starts at the folder you were browsing; **(repository root)** means the top of the repository.
5. Optionally add **Properties**: a name and one or more values, separated by commas. They are set on every file you upload in this dialog.
6. Drop files on the area **Drop files here or click to choose files to deploy**, or click it to choose files. Each file is uploaded straight away.
7. Each file shows **Uploading…**, then **Deployed**. **Deployed (content already on the server)** means the server already had the same bytes and only linked them.

For Maven, Ansible and Chef repositories the dialog can build the path for you; see [Upload, download and delete](/docs/artifacts/upload-download-delete).

### Download a file

1. In [Artifacts](/artifacts), open the folder and select the file.
2. In the details pane, choose **Download**.

You can also right-click a file in the folder list and choose **Download**. A folder downloads as one archive with **Download as zip**.

## On the native backend

### Upload a file

The **Upload** card sits at the bottom of the [Artifacts](/) page. It only appears when you have write access to at least one repository.

1. Enter the **Repository** key.
2. Optionally enter a **Destination path**, such as `tools/demo.bin`. Leave it empty to use the file name.
3. Choose the **File**. The maximum is 1 GiB.
4. Choose **Upload**. Arsenal first computes the SHA-256 of the file in your browser, then uploads it with that checksum.

When it is done you see the path, **Awaiting scan** and the SHA-256.

> **Note:** A new file cannot be downloaded yet. It starts with status `unscanned` and becomes available after an operator releases it. Uploading to a path that already holds a file fails; choose another path.

### Download a file

1. Search for the file in **Find a file** on the [Artifacts](/) page.
2. In the **Files** table, choose **Download** in the row of the file.

**Download** only appears for files you may download, such as files with status `released` or `clean`.

## Next steps

- [Set up your client](/docs/getting-started/set-me-up) to upload and download from the command line.
- Read [Upload, download and delete](/docs/artifacts/upload-download-delete) for copy, move, delete and the trash can.
