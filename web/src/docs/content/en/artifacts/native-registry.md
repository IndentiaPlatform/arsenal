---
title: Files on the native backend
description: Find, upload, download and delete files on the native IndentiaDB backend, and what each file status means.
order: 7
---

# Files on the native backend

On the native IndentiaDB backend, the **Artifacts** page (`/`) is a search-first view of your files. There is no folder tree, no Deploy dialog, no properties and no package view. This page describes what is there.

To tell which backend you are on, see [Backends and storage](/docs/concepts/backends-and-storage).

## Find a file

The **Find a file** card has three fields.

| Field | What to enter |
|---|---|
| **Search mode** | **File name** matches a name with `*` and `?` wildcards, for example `*.zip`. The term may not contain `/`. **Path or SHA-256** matches part of a path, or a full SHA-256 digest. |
| **Query** | The name pattern, path fragment or digest. At most 512 characters. |
| **Repository** | A repository key, or empty for **All repositories**. |

Choose **Search**. You only see files in repositories you may read. Administrators see every repository.

In **Path or SHA-256** mode without a repository, Arsenal returns at most 50 hits and says **First 50 results. Refine your search.** when you reach that limit. A single word of 4 to 32 letters and digits also finds paths with one typo in it.

The header search box (**Find a path or SHA-256…**) runs the same path-or-digest search from anywhere.

Above the results, four figures summarize the hits: **Matching files**, **Repositories**, **Combined size** and **Rejected**.

## Read the results

The **Files** table shows **Repository**, **Path**, **Bytes**, **Status** and **Actions**. Open the **SHA-256** line under a path to see the full digest.

The status comes from the quarantine state of the file:

| Status | Meaning | Downloadable |
|---|---|---|
| `unscanned` | Uploaded, waiting for a scan decision. | No |
| `clean` | Scanned and found clean. | Yes |
| `released` | An operator released it. | Yes |
| `rejected` | An operator rejected it. | No |
| `not_quarantined` | Imported from another source; downloadable once the copy is verified against its SHA-256. | Only when verified |
| `deleted` | Removed; the path is kept as a tombstone. | No |

Downloading a file that is not downloadable returns *not found*, even when the row shows a **Download** button.

## Download a file

Choose **Download** in the row. Arsenal checks the stored bytes against the SHA-256 before it sends anything. If they do not match, the download fails instead of delivering a corrupt file.

From a script, send your login and API key as a bearer token:

```sh
curl -fSL -H "Authorization: Bearer $ARSENAL_LOGIN:$ARSENAL_KEY" \
  -o demo.bin "https://arsenal.example.com/artifactory/libs/example/demo.bin"
```

> **Note:** Keep `ARSENAL_KEY` out of scripts and repositories. Load it from your secrets manager when the command runs.

## Upload a file

The **Upload** card appears when you are an administrator or have the `write` grant on at least one repository.

1. Enter the **Repository** key.
2. Optionally enter a **Destination path**. Leave it empty to use the file name.
3. Pick the **File** and choose **Upload**.

Your browser first computes the SHA-256 of the file, then uploads it with that digest. The server checks the digest and the length and rejects the upload if either differs.

Rules:

- A file can be at most 1 GiB.
- A path that already exists cannot be overwritten; the upload fails with a conflict.
- Paths may not contain `\`, empty segments, `.` or `..`.

When the upload succeeds you see the path, **Awaiting scan** and the digest. The file stays `unscanned` and nobody can download it until it is released.

From a script, the upload needs the length and the SHA-256 header:

```sh
sha=$(shasum -a 256 demo.bin | cut -d' ' -f1)
curl -fS -X PUT -H "Authorization: Bearer $ARSENAL_LOGIN:$ARSENAL_KEY" \
  -H "X-Checksum-Sha256: $sha" --data-binary @demo.bin \
  "https://arsenal.example.com/artifactory/libs/example/demo.bin"
```

## Release or reject an upload

There is no button in the web app to release or reject a file. An operator records the decision with the command-line tool on the server. Ask your administrator, or see [Operations](/docs/operations/index).

## Delete a file

**Delete** appears in a row when you have the `delete` grant on that repository and the row shows a digest. Confirm the dialog. Arsenal sends the digest with the request, so you can only delete the exact version you saw; if someone replaced it in the meantime, the delete fails.

A deleted file disappears from search and downloads. Its path stays as a tombstone, and the bytes are not freed from disk.

## Start a job for a file

Administrators see **Job** next to files with a digest. It opens [Jobs](/admin/jobs) with the repository, path and digest filled in, for example to queue an integrity check. See [Administration](/docs/administration/index).

## Check your access

**My access** (the button at the top of the page, or `/profile`) shows your user, your role and, per repository, the actions you may take: `read`, `write` and `delete`. Administrators see *Full access to every repository*. Grants are managed on the server, not in the web app.
