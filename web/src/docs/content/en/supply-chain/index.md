---
title: Supply chain
description: What Arsenal records about the software supply chain, what it computes itself and what it never decides.
order: 0
---

# Supply chain

The supply-chain features help you answer questions such as "which production applications run an image with this finding?" or "which builds need a rebuild because their base image has an issue?". They work on **evidence that someone published**: inventories of images, components, licenses, findings, workloads and builds.

> **Warning:** Arsenal does not scan images, does not verify signatures and does not approve or block images. Statuses such as `approved` or `rejected` and every finding come from whoever published the inventory. Arsenal stores them, links them and reports on them. Treat a report as an answer about the published data, not as a security approval.

## What Arsenal does and does not do

| Arsenal does | Arsenal does not |
| --- | --- |
| Accept an inventory only from a released file, and check its structure before storing it | Generate SBOMs or inventories |
| Store each inventory as an immutable revision named by its SHA-256 | Run a vulnerability, license or malware scanner |
| Compute five impact reports over one revision | Verify signatures or attestations |
| Show the latest published inventory next to a container image digest | Stop a pull or deployment because of a finding or a `rejected` status |
| Keep everything per tenant | Check that published findings, suppliers or licenses are correct |

What Arsenal computes is the **graph work**: following dependencies, base images and workloads through a published inventory. The facts at the ends of that graph are the publisher's.

## Where to find it

On the IndentiaDB runtime, system administrators see **Supply chain** at [/admin/supply-chain](/admin/supply-chain) and **Jobs** at [/admin/jobs](/admin/jobs), in the **Operations** group of the sidebar. Other accounts do not see these screens.

| Task | Page |
| --- | --- |
| Prepare and publish an inventory | [Publish an inventory](/docs/supply-chain/inventory) |
| Run the impact reports | [Supply-chain reports](/docs/supply-chain/reports) |
| See the inventory of one container image | [Inventory on container images](/docs/supply-chain/image-evidence) |

## On the legacy compatibility backend

The legacy compatibility backend has its own screens for security scans, policies, watches, SBOMs, curation, evidence, governance, build info, release bundles, lifecycle stages and distribution. They depend on services of that backend and are not available on the IndentiaDB runtime. See:

- [Scans, evidence and governance on the legacy backend](/docs/supply-chain/legacy-security)
- [Builds, release bundles and distribution on the legacy backend](/docs/supply-chain/legacy-releases)

## Related

- File quarantine and release decisions for generic files are described in [Artifacts](/docs/artifacts/index).
- Review and release of model snapshots is described in [Models](/docs/models/index).
- Running the queue worker that processes jobs is an operator task; see [Operations](/docs/operations/index).
