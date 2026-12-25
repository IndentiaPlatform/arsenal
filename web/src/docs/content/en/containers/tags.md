---
title: Tags
description: Create, move, expire, protect, delete and filter the tags of a repository.
order: 4
---

# Tags

A tag is a name that points to one image digest. Tags can move; digests never change. The **Tags** tab of a repository lists every tag with its digest, platform, size, last change, the account that made it and the expiry.

## Find a tag

- Type in the search box (**Tag, platform or digest**) to match on tag name, digest, account or platform.
- Use the **Status** list to show **All tags**, **Active**, **Protected** or **Expired** tags.

Tags are sorted by last change, newest first. A lock icon marks a protected tag. Select a tag name or digest to open the image.

For tags that have not expired, the copy button next to the name copies a pull command such as `podman pull <registry-host>/<org>/<repo>:<tag>`.

## Who can change tags

Creating, moving, expiring, deleting and restoring tags needs **Write** access on a repository that is not read only. Protecting and unlocking needs **Admin**. Readers see a **Details** link instead of the actions.

## Create a tag

1. Open the **Tags** tab and select **New tag**.
2. Choose the **Image** by digest and platform.
3. Enter the **Tag** name and select **Save**.

The **New tag** button appears once the repository has at least one image. To add a tag to a specific image, select **Add tag** on any row with that digest, or on the image page.

Tag names have at most 128 characters: letters, digits, `.`, `_` and `-`. They do not start with `.` or `-`.

## Move a tag

Use **New tag** or **Add tag** with the name of a tag that already exists. The tag then moves to the image you chose. The previous digest stays in [Tag history](/docs/containers/tag-history), so you can move it back.

A push with an existing tag name moves the tag in the same way.

Moving a tag clears its expiry. A protected tag cannot be moved.

## Set or clear an expiry

1. Select **Expiry** on the tag row.
2. Pick a date and time in **Local time**, or leave the field empty to clear the expiry.
3. Select **Save**.

The time must lie in the future. Once it has passed, the tag shows the **Expired** badge and:

- pulling by that tag returns `404`,
- the tag no longer appears in the registry tag list or the tag counts,
- the tag still appears under the **Expired** filter, where you can delete it or set it again,
- the image itself stays available by digest.

Expiry is set per tag in the web app. Image labels do not set it.

## Protect a tag

Protecting a tag makes it immutable until an admin unlocks it.

1. Select **Protect** on the tag row and confirm.

A protected tag:

- loses its expiry,
- cannot be moved, deleted, restored or given an expiry,
- is skipped by retention and by mirror syncs,
- makes a push to that tag fail with `409 CONFLICT`.

Select **Unlock** to lift the protection.

## Delete a tag

1. Select **Delete** on the tag row.
2. Confirm.

Only the tag is removed. The image and its layers stay in the repository, can still be pulled by digest and keep counting towards storage. The deletion is recorded in [Tag history](/docs/containers/tag-history), where you can restore the tag.

If someone moved the tag after your page loaded, the delete is refused with "Name in use, tag protected or data changed. Review and retry." and the list reloads. Check the new state before you try again.

Protected tags cannot be deleted. Deleting a tag through the registry API is described in [Client setup](/docs/containers/client-setup#delete-a-tag-from-a-client).

## Reference

| Column | Meaning |
| --- | --- |
| Tag | Tag name; lock icon when protected |
| Digest | Short form of the image digest; links to the image |
| Platform | `os/architecture` from the image config, or the platforms of an index |
| Size | Total size of config and layers |
| Updated | Time of the last change and the account that made it |
| Expires | Expiry time, **Expired**, or `—` |
| Actions | **Add tag**, **Protect** or **Unlock**, **Expiry**, **Delete** |
