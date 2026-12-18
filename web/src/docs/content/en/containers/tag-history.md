---
title: Tag history and restore
description: See every change to every tag and put a tag back on an earlier image.
order: 6
---

# Tag history and restore

Arsenal records every change to a tag: which tag, what it pointed to before, what it points to now, who did it and when. The **Tag history** tab shows this record, newest first, and lets you restore a tag to an earlier digest.

## Read the history

| Column | Meaning |
| --- | --- |
| Time | When the change happened |
| Tag | The tag that changed |
| Action | What happened, for example **Push**, **Tagged**, **Tag removed**, **Restored**, **Copied**, **Tags mirrored** or **Pruned** |
| Previous digest | Where the tag pointed before, or `—` for a new tag |
| New digest | Where the tag points now, or `—` when it was removed |
| Account | Who made the change |
| Restore | **Restore** button, when a restore is possible |

Use **Search tag history** to filter on tag, digest or account.

The history keeps changes made through the web app, the registry API, builds, retention and mirroring. Changes to an expiry or to protection are not tag moves; they appear in the [usage logs](/docs/containers/activity-and-logs), not here.

## Restore a tag

1. Open **Tag history** and find the entry with the digest you want back.
2. Select **Restore** and confirm.

The tag then points to that entry's new digest. For an entry where the tag was removed, it points to the digest the tag had before the removal. The restore is recorded as a new **Restored** entry, so you can undo it the same way.

A restore also clears any expiry on the tag.

**Restore** appears only when:

- you have **Write** access and the repository is not read only,
- the tag is not protected,
- the tag does not already point to that digest without an expiry.

## Stale edits

Every change in the web app is sent together with the version of the organization data that your page loaded. If someone else changed the organization in the meantime, Arsenal refuses the change with "Name in use, tag protected or data changed. Review and retry." and reloads the data. Look at the new state, then try again if the change still makes sense.

This keeps two people from overwriting each other's tag changes without seeing them.
