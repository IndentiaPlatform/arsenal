---
title: Supply-chain reports
description: Run the five impact reports over a published inventory and understand exactly what each one selects.
order: 2
---

# Supply-chain reports

The **Supply chain** page runs five reports over one published inventory revision. Each report follows the links in the inventory (dependencies, base images, workloads and builds) and lists what it finds. The findings, statuses, licenses and suppliers in the results are the publisher's data.

## Run a report

You need to be a system administrator.

1. Open [Supply chain](/admin/supply-chain).
2. Choose the **Inventory revision**. Select one of the revision buttons, or type or paste the SHA-256. When only one revision exists, it is chosen for you.
3. Choose the **Report**.
4. For reports that support it, enter an **Issue (optional)**, for example `CVE-2021-44228`, to limit the report to one finding. The match is exact.
5. Select **View report**.

The result shows the report name, the number of results, the capture time and the revision, and a table. Values that hold more data, such as the evidence per supplier, open with **Details**.

Select **Queue report** instead to run the report as a job. Arsenal opens [Jobs](/admin/jobs) with that job, where you can follow it and read the result later.

The revision buttons show 25 revisions at a time, sorted by their hash, not by date. Use **Previous** and **Next** to page. The capture time appears once you run a report.

## The reports

| Report | Issue filter | Columns |
| --- | --- | --- |
| Affected applications | Yes | `application`, `workload`, `image`, `digest`, `package`, `issue` |
| Licenses | No | `image`, `digest`, `package`, `license` |
| Rejected images | No | `workload`, `image`, `digest` |
| Rebuilds | Yes | `build`, `digest`, `base`, `issue` |
| Suppliers | Yes | `supplier`, `risks`, `evidence` |

### Affected applications

Lists running workloads in the environment `production` whose image contains a component with a finding, directly or through other components.

- Only workloads marked as running count.
- Only the environment named exactly `production` counts.
- Findings recorded on the image itself, rather than on a component, are not included.

Use it to answer: "Which production applications run something affected by this issue?"

### Licenses

Lists indirect components (dependencies of dependencies) whose license is in the inventory's `forbiddenLicenses`.

- Components the image depends on directly are left out; this report is about licenses that came in through other packages.
- The license must match a forbidden identifier exactly.

### Rejected images

Lists running workloads, in any environment, that use an image the publisher marked `rejected`.

Arsenal does not reject images itself. The status comes from the inventory, and a rejected image can still be pulled and deployed.

### Rebuilds

Lists builds whose image is based, directly or through other base images, on an image that has a finding, either on the base image itself or on one of its components. `base` is the digest of the affected base image.

Use it to answer: "Which builds need a rebuild because a base image has this issue?"

### Suppliers

Groups indirect components with findings by supplier, and ranks suppliers by the number of findings (`risks`). **Details** in `evidence` shows the image digest, package and issue for each one.

As with the licenses report, direct dependencies are left out.

## Reading the results

- An empty result means the published data contains no match. It does not mean an image is safe.
- Results only cover the images and workloads in that revision. Publish a new inventory to see changes.
- Every report runs on one revision at a time. To compare, run the same report on two revisions.
