---
title: Publish an inventory
description: Prepare an inventory of images, components, workloads and builds, and publish it as an immutable revision.
order: 1
---

# Publish an inventory

An inventory is a JSON document that describes, at one moment, which images exist, what they contain, what they are built on, where they run and which builds produced them. Arsenal stores it as a graph and runs the [supply-chain reports](/docs/supply-chain/reports) over it.

You produce the inventory with your own tools: an SBOM generator, a scanner, your cluster and your CI. Arsenal checks that it is complete and consistent. It does not check whether the facts in it are true.

## Publish from the web app

You need to be a system administrator, and a queue worker must be running on the server.

1. Upload the inventory JSON file to a generic file repository. See [Artifacts](/docs/artifacts/index).
2. Have the file released. Uploaded files are held until an operator releases them, and only a released or clean file can be published.
3. Open [Jobs](/admin/jobs). Under **File job**, fill in **Repository**, **Path** and **SHA-256** of the file. From a search result on the Artifacts page you can also select **Job**, which opens this form already filled in.
4. Select **Publish inventory**.

The job then appears under **Queue and history**. Open it to follow its state. When it is completed, the **Result** shows the `revision`, the number of stored `triples` and `capturedAt`. The revision now appears on [Supply chain](/admin/supply-chain).

**Verify integrity** in the same form only reads the file and compares its SHA-256. It does not release or publish anything.

An operator can also publish a file directly with the operator CLI (`publish SNAPSHOT.json`).

### Why a publication fails

- The file is not released or clean, is larger than 16 MiB, or changed after you entered its SHA-256.
- The JSON does not meet the rules below.

A failed job is retried up to three times and then marked `failed`.

## Revisions

Each publication becomes a **revision**, named by the SHA-256 of its stored content.

- Revisions never change. A new inventory becomes a new revision; older revisions stay available.
- Publishing the same content again gives the same revision.
- There is no way to delete a revision in the web app.
- A revision belongs to one tenant and is only visible there.

## Inventory format

```json
{
  "capturedAt": "2026-12-17T12:00:00Z",
  "forbiddenLicenses": ["GPL-3.0-only"],
  "images": [
    {
      "digest": "sha256:<64 hex>",
      "name": "checkout:1.0",
      "status": "rejected",
      "findings": [],
      "bases": ["sha256:<digest of the base image>"],
      "direct": ["web"],
      "components": [
        {
          "ref": "web",
          "purl": "pkg:maven/example/web@1",
          "supplier": "Web",
          "licenses": ["MIT"],
          "findings": [],
          "dependsOn": ["log"]
        },
        {
          "ref": "log",
          "purl": "pkg:maven/org.apache.logging.log4j/log4j-core@2.14.1",
          "supplier": "Apache",
          "licenses": ["Apache-2.0"],
          "findings": ["CVE-2021-44228"],
          "dependsOn": []
        }
      ]
    }
  ],
  "workloads": [
    {
      "id": "eu/shop/deploy/checkout/app",
      "application": "Checkout",
      "environment": "production",
      "digest": "sha256:<64 hex>",
      "running": true
    }
  ],
  "builds": [
    { "id": "checkout/42", "digest": "sha256:<64 hex>" }
  ]
}
```

The example is shortened: a real inventory must also list the base image under `images`.

### Top-level fields

| Field | Meaning |
| --- | --- |
| `capturedAt` | When the data was collected, as a UTC timestamp ending in `Z` |
| `forbiddenLicenses` | License identifiers your policy forbids; used by the licenses report |
| `images` | Every image the inventory talks about, including base images |
| `workloads` or `clusters` | Where images run; give one of the two |
| `builds` | Which build produced which image |

### Images

| Field | Meaning |
| --- | --- |
| `digest` | `sha256:` digest of the image; the key that links everything |
| `name` | Human-readable name, for example `checkout:1.0` |
| `status` | `approved`, `rejected` or `unknown`, as decided by the publisher |
| `findings` | Finding IDs that apply to the image itself |
| `bases` | Digests of base images; each must also be listed under `images` |
| `direct` | `ref`s of the components the image depends on directly |
| `components` | Every component in the image, direct and indirect |

Instead of `direct` and `components` you can give a `bom` field with a CycloneDX JSON document. Arsenal then takes components, suppliers, licenses, dependency edges and open vulnerabilities from it:

- The SBOM's root component is the image. If it carries a SHA-256 hash, that hash must match `digest`.
- Nested components are refused; give flat components with dependency edges.
- Vulnerabilities with analysis state `not_affected`, `false_positive`, `resolved` or `resolved_with_pedigree` are skipped. Other vulnerabilities must name the affected components, without version ranges.
- A component without a supplier gets supplier `Unknown`.

### Components

| Field | Meaning |
| --- | --- |
| `ref` | ID of the component within this image |
| `purl` | Package URL with a version, such as `pkg:npm/left-pad@1.3.0` |
| `supplier` | Who supplies the component |
| `licenses` | License identifiers |
| `findings` | Finding IDs, for example CVE numbers |
| `dependsOn` | `ref`s of components this one depends on |

A component belongs to one image. The same package in another image is a separate component, because it can have other dependencies, findings or suppliers there.

### Workloads

Give either a `workloads` list (as in the example) or a `clusters` list with, per cluster, a `name`, an `environment` and the complete Kubernetes `PodList` in `pods`. From a pod list Arsenal keeps only running containers, their image digest (from `imageID`) and the application name from the label `app.kubernetes.io/part-of`, `app.kubernetes.io/name` or `app`. Pod specs, environment variables, annotations and secret references are not stored.

The reports treat the environment named exactly `production` as production.

## Checks before storing

Arsenal refuses the inventory when:

- `capturedAt` is not a UTC timestamp,
- an image digest is not a `sha256:` digest, or appears twice,
- a base, workload or build refers to a digest that is not in `images`,
- base images form a cycle,
- a component cannot be reached from the image's direct components,
- a `purl` has no version,
- a `status` is not `approved`, `rejected` or `unknown`,
- a text value is empty, longer than 2048 characters, has leading or trailing spaces or contains control characters,
- a pod list is incomplete or a running container lacks a digest or an application label.

These checks protect the reports from silently missing data. They say nothing about whether the findings, licenses or statuses are right.
