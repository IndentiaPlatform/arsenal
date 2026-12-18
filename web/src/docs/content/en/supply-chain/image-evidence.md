---
title: Inventory on container images
description: See the published inventory for one image digest on its image page, and what that panel does and does not tell you.
order: 3
---

# Inventory on container images

When an inventory mentions a container image digest, system administrators see that data on the image page of the container registry, in the **Published inventory** panel.

## Open the panel

1. Open a repository in [Container repositories](/containers) and select the **Images** tab.
2. Open an image by its digest.
3. Scroll to **Published inventory**.

The panel is only shown to system administrators, and the server only answers them.

## What the panel shows

Arsenal looks up the digest in every published revision and shows the one with the most recent capture time.

- A badge with the image `status` from the inventory: `approved`, `rejected` or `unknown`. `rejected` is shown in red.
- The capture time and a **Reports** link to [Supply chain](/admin/supply-chain).
- The revision hash.
- **Findings**: findings recorded on the image itself, if any.
- A table of components with **Package**, **Supplier**, **License** and **Finding**. It contains every component the image depends on, directly or indirectly. A component with several licenses or findings appears once per combination.
- A table of **Workload**, **Environment** and **Status** for workloads that use this image, when the inventory lists any.

Each table holds at most 501 rows. When that limit is reached, the panel says "Limited to 501 rows per table."

When no revision mentions the digest, the panel says "No published inventory for this digest."

## How to read it

> **Warning:** The panel repeats what was published. An `approved` badge is someone else's decision, recorded in the inventory. Arsenal did not scan the image, verify a signature or approve anything, and a `rejected` image can still be pulled.

- The match is by digest only, never by tag or repository name. The same digest in two repositories shows the same inventory.
- Moving a tag does not move the inventory. Open the digest the tag points to now.
- An image without published inventory is not "clean"; there is simply no data.
- Next to it, **Attachments and attestations** lists manifests attached to the image, such as signatures or SBOMs pushed with a client. Arsenal does not read or verify those; it only lists them. See [Images and copying](/docs/containers/images).

To publish or update the data behind this panel, see [Publish an inventory](/docs/supply-chain/inventory).
