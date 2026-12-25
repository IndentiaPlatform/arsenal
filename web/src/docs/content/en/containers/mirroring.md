---
title: Mirroring
description: Keep tags of one repository in sync with another repository in the same organization.
order: 8
---

# Mirroring

A mirror rule copies tags from a source repository into a destination repository of the same organization, now and whenever the source changes. Use it to publish a selection of tags, such as release tags, to a wider audience without giving that audience access to the source.

Mirroring works only between repositories of the same Arsenal organization. It cannot pull from an external registry and it does not replicate to another site.

## Set up a mirror

You need to be an owner of the organization.

1. Open the destination repository and select the **Mirroring** tab.
2. Select **Configure mirror**.
3. Choose the **Source repository**.
4. Enter a **Tag pattern (* and ?)**, for example `v*` or `release-?.?`. `*` matches any run of characters, `?` matches one character. `*` mirrors every tag.
5. Select **Sync now**.

Arsenal copies the matching tags straight away and shows the source, the pattern, the status and the result of the last sync: the time, how many tags changed and how many were skipped.

> **Warning:** Everyone who can read the destination can pull the mirrored images. Matching tags that already exist in the destination are moved to the source's image.

## How syncing works

- A sync copies each matching, non-expired source tag with its image, layers, child manifests and expiry.
- After that, any change to a source tag (push, new or moved tag, restore, copy, expiry change, protecting a tag, build) triggers a sync of every mirror that uses the source.
- Tags removed at the source stay in the destination. Delete them there if you want them gone.
- A protected tag in the destination that points elsewhere is not overwritten. It is counted as **skipped**.
- The destination's own retention setting applies after each sync.
- Select **Sync now** again at any time to run a full sync.

## Rules and restrictions

- A mirror destination accepts no direct pushes or tag changes. It shows as **Read only**, and clients get `403 DENIED` on push.
- The source cannot be a mirror destination itself, and the destination cannot be the source of another mirror. Mirrors do not chain.
- A repository cannot mirror itself.
- The destination must not be archived or read only when you set up the rule.
- Only organization owners see the mirror rule. Other readers see a read-only repository.

## Pause and stop a mirror

To pause, open **Settings** of the destination and tick **Read only. Block pushes and tag edits.** The status changes to **Paused** and changes at the source are no longer copied. A mirror is also shown as **Paused** while its source is archived. Untick read only to resume; the next source change or **Sync now** catches up.

To stop, select **Stop mirroring** and confirm. The destination keeps its tags and images and accepts pushes again, unless you made it read only.

## In the logs

A mirror rule change is logged as **Mirror configured**. Each sync that changed tags is logged as **Tags mirrored** on the destination, with the number of tags; the activity chart counts those as tag changes. In the destination's tag history the changed tags have the action **Tags mirrored**.
