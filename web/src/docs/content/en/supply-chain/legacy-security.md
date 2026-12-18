---
title: Scans, evidence and governance on the legacy backend
description: The security scan, evidence and governance screens that exist only on the legacy compatibility backend.
order: 4
---

# Scans, evidence and governance on the legacy backend

The screens on this page exist only when the web app talks to the legacy compatibility backend. On the IndentiaDB runtime their URLs show "Unavailable on this server". Even on the legacy backend, a screen or button only works when the server offers the service behind it; otherwise you see "Not available on this server".

> **Note:** These screens show what the legacy backend and its connected services report. A finding, a verified badge or a passed evaluation is only as good as the service that produced it. The web app adds no checks of its own.

## Security scans

**Security scans** at `/admin/scanning` is for administrators. It has these tabs:

| Tab | What you can do |
| --- | --- |
| Scans | **Start scan** for an artifact or a repository by its UUID. Open a scan's **Findings**, then **Accept risk** with a reason and expiry date, or **Revoke** an acceptance. |
| Violations | Read policy violations, filtered by watch name |
| Policies | **Create**, **Edit** and delete policies, with a guided form (minimum severity, block downloads, fail the build) and **Continue in JSON** for the full document |
| Watches | **Create**, **Edit** and delete watches; a watch ties policies to resources |
| Ignore rules | **Ignore a CVE** for a project with a reason and expiry, or delete a rule |
| SBOM | **Generate SBOM** in CycloneDX or SPDX for an artifact UUID, and **Download** it as JSON |
| Reports | **New report** on vulnerabilities, licenses, operational risks or violations; **Export** a finished report as CSV, JSON or PDF |
| Curation | Enter a staging repository UUID, then **Approve** or **Block** staged packages |

Every row has **Details** with the raw record.

What to keep in mind:

- Scans run in a scanning service of the legacy backend. Without that service there are no findings.
- Only security rules in policies are evaluated. License and operational-risk rules are stored but not evaluated.
- Container image scanning is not covered.

## Evidence

An **Evidence** tab appears on artifact details and package versions. On build runs and release bundle versions it appears only when the server offers the evidence lookup for them.

The list shows per record whether it is **Verified**, its type and provider, the subject, and when and by whom it was created. **View** opens the predicate, the specification and the signature details (key alias, algorithm, fingerprint, signing time, public key). **Download** saves the whole record as JSON. Administrators can **Delete evidence**.

> **Warning:** The **Verified** badge shows the `verified` value the server returns. The web app does not check signatures itself. A record without that value shows **Not verified**.

## Governance

**AppTrust Governance** at `/governance` is for administrators. The page is in English only. It has these tabs:

- **Applications**: **Register Application**, list evaluations per application, and **Manual evaluation**.
- **Policies**: **Create Governance Policy** with a maximum number of critical CVEs, enforce or warn, and whether a signature is required.
- **Waivers**: **Request waiver**; administrators **Approve**, **Reject** or **Revoke** waivers.
- **Activity Log**: changes made in governance.

A **Manual evaluation** records the facts you type in: bundle, version, stage, CVE counts, whether it is signed, licenses and evidence types. Arsenal does not check those facts against the artifacts. Have them verified independently before you rely on the outcome.

## Runtime

**Runtime Security** at `/runtime` lists registered clusters and their workloads, and counts images known in Arsenal versus unknown images. It needs runtime collectors that report to the legacy backend.

For the supply-chain features of the IndentiaDB runtime, see [Supply chain](/docs/supply-chain/index).
