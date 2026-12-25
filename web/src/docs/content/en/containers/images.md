---
title: Images and copying
description: Inspect manifests, layers, platforms, labels, child manifests and attachments, and copy an image to another repository.
order: 5
---

# Images and copying

The **Images** tab lists every manifest stored in the repository, tagged or not. An image stays here after its last tag is deleted or pruned, and you can still pull it by digest.

## The image list

Use **Find images** to search on digest, platform, tag or label value. Images are sorted by the time they were stored, newest first.

| Column | Meaning |
| --- | --- |
| Digest | Short digest; links to the image page |
| Tags | Tags that currently point to the image |
| Platform | `os/architecture`, the platforms of an index, or the artifact type for non-image artifacts |
| Layers | Number of layers, not counting the config |
| Size | Config and layers; for an index, the total of its child images |
| Stored | When the manifest was first stored; for a copied or mirrored image, the time in the source repository |

## The image page

Open an image from the list, a tag or a digest link. The page shows:

- the platform, the size and the media type, for example `application/vnd.oci.image.manifest.v1+json`,
- a pull command by digest, such as `podman pull <registry-host>/<org>/<repo>@sha256:<digest>`,
- the tags that point to it,
- for an index: a link to each child manifest with its platform,
- for an attachment: **Subject**, the image it belongs to,
- **Labels**: the labels from the image config, as `key = value`,
- **Attachments and attestations**: manifests in this repository whose subject is this image, with their artifact type,
- **Published inventory**, for system administrators only,
- **Manifest**: the stored manifest as JSON.

The platform and labels come from the image config at push time. Arsenal reads `os`, `architecture` and `config.Labels`; it does not interpret other config fields.

> **Note:** The attachments box always says "No scan status or signature verified." Arsenal lists attachments but does not run scanners or verify signatures. The **Published inventory** box shows only data that someone published for this digest. See [Inventory on container images](/docs/supply-chain/image-evidence).

## Add a tag to this image

Select **Add tag**, enter the **Tag** and select **Save**. If a tag with that name exists, it moves to this image. See [Tags](/docs/containers/tags).

## Copy an image to another repository

**Copy to** copies an image into another repository of the same organization and tags it there. You need read access on the source and write access on the destination.

1. Open the image page.
2. Select **Copy to**.
3. Choose the destination **Repository** and enter the **Tag**.
4. Select **Save**.

The list only offers repositories in the same organization that you can write to and that are not archived, read only or a mirror destination. If there is none, the button does not appear.

Arsenal copies the image together with everything it needs: its layers, the child manifests of an index and the subject it is attached to. Attachments that point at the image (signatures, SBOMs) are not copied along. Content already in the destination is not stored twice and counts once towards the organization quota.

The copy shows up as **Copied** in the activity and as `copy` in the destination's tag history. To copy between organizations, use a client such as skopeo; see [Client setup](/docs/containers/client-setup#pull-an-image).

## Deleting images

You cannot delete an image or its layers, only tags. See [Storage and quotas](/docs/containers/storage-and-quotas).
