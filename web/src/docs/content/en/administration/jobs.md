---
title: Jobs
description: Queue integrity checks, inventory publication and reports, and follow their state on the Jobs page.
order: 5
---

# Jobs

The **Jobs** page at `/admin/jobs` lists the background work of the IndentiaDB runtime and lets administrators submit new work. It is available to administrators only. The page does not exist in this form on the legacy compatibility backend.

## Who runs the jobs

The API only records a job. A separate **worker** process picks it up:

```sh
bws run -- node registry/cli.mjs worker
```

Run at least one worker with the same tenant, catalog revision, IndentiaDB endpoint and blob directory as the API. Without a worker, jobs stay `pending`. The worker can also process a single job and exit with `node registry/cli.mjs work`. See [Installation](/docs/operations/installation).

## Submit a file job

The **File job** card takes **Repository**, **Path** and **SHA-256** (64 lowercase hex characters). It has two buttons:

| Button | Job kind | What happens |
| --- | --- | --- |
| **Verify integrity** | `integrity` | The worker reads the current file and checks its size and SHA-256. The result shows **Integrity verified** or **Integrity check failed**. |
| **Publish inventory** | `publish` | The worker reads a released JSON inventory of up to 16 MiB, checks it and publishes it as an immutable supply chain graph. The result holds the new revision. |

> **Note:** An integrity check never releases a file. Only publish an inventory that has been released; the job refuses anything else.

On the **Artifacts** page administrators see a **Job** button next to each file. It opens this page with repository, path and digest filled in.

## Queue a report

Supply chain reports can run directly or as a job. On **Supply chain** (`/admin/supply-chain`), choose an inventory revision and a report, then **Queue report**. You land on this page with the new job open. Reports and their columns are described in [Supply chain](/docs/supply-chain/index).

A queued result is limited to 256 KiB. Use **View report** on the Supply chain page for larger results.

## Follow a job

**Queue and history** lists jobs 25 at a time, with **ID**, **Type**, **Status** and **Created**. Use **Previous** and **Next** to page. The list refreshes every few seconds while a job is `pending` or `running`; **Refresh** reloads it manually.

Click an ID, or enter a **Job ID** and choose **Open job**, to see **Job details**: status, **Attempts**, the task fields and the **Result** as JSON. You can share a direct link: `/admin/jobs?id=<job-id>`.

### States

| State | Meaning |
| --- | --- |
| `pending` | Waiting for a worker. |
| `running` | Claimed by a worker with a two-minute lease. If the worker dies, another worker takes over after the lease expires. |
| `completed` | Done. Check the result: an integrity job can complete with `verified: false`. |
| `failed` | Failed after the last attempt. A job gets at most three attempts. |
| `review` | Needs a person: for example an imported scan that found no packages or could not run. |
| `archived` | A read-only reference to a job imported from the legacy backend's history. |

## Imported jobs

When you migrate from the legacy backend, scan queues and job history can be imported with `stage-scans` and `stage-history`. Supported offline vulnerability scans run on the worker when `ARSENAL_TRIVY_BIN` and `ARSENAL_TRIVY_CACHE` are set; everything the worker cannot run is kept as `review`. See [Upgrades and migration](/docs/operations/upgrades).
