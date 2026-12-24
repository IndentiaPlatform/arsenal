---
title: Monitoring and audit
description: How to check that Arsenal is healthy and where activity is recorded, on both runtimes.
order: 6
---

# Monitoring and audit

## On the IndentiaDB runtime

The native runtime has no monitoring dashboard in the web client. You monitor it from outside with its health routes and your reverse proxy logs, and you read activity from the records it keeps.

### Health routes

| Route | Authentication | Answer |
| --- | --- | --- |
| `GET /health` | None | `200` while the process runs (liveness). |
| `GET /readyz` | None | `200` when IndentiaDB answers and the catalog marker or at least one account is present, otherwise `503` (readiness). |
| `GET /artifactory/api/system/ping` | None | `OK` as plain text. The sign-in page uses it to show whether the service is reachable. |

Details are in [Health checks and logs](/docs/operations/health-and-logs).

### Where activity is recorded

| What | Where to look |
| --- | --- |
| Background work | [Jobs](/docs/administration/jobs): every job with its state, attempts and result. |
| Container registry events | **Usage logs** at `/usage-logs`: push, pull, tag and settings changes per organization, filterable by action and UTC period, and exportable as `arsenal-usage.json`. The page holds the latest 2,000 events per organization. See [Containers](/docs/containers/index). |
| Container tag history | The tag history of each container repository, with actor and time. |
| Model decisions | Release and revocation of model snapshots, see [Models](/docs/models/index). |
| HTTP requests | Your reverse proxy's access log. The native server does not log requests itself. |

> **Note:** There is no general audit trail for file uploads, downloads, sign-ins or account changes on this runtime, and no audit export to a SIEM. Account changes are made with the operator CLI; keep its output or your secret manager's audit log if you need a record.

## On the legacy compatibility backend

The legacy compatibility backend has these screens under **Administration**, group **Operations**:

| Screen | Route | What it shows |
| --- | --- | --- |
| **Dashboard** | `/admin/monitoring/dashboard` | Requests per minute, error rate, p95 latency, downloads, uploads, failed sign-ins, scans, storage against its quota, the database pool and the scan queue, with charts of the last 24 hours. Refreshes every 30 seconds. |
| **Transfers** | `/admin/monitoring/transfers` | What this instance sends to and receives from its peers: the instances with the speed in each direction, every running transfer with progress and time left, the speed over the last 15 minutes, and what waits, failed or arrived. Refreshes every 2 seconds. |
| **Monitoring** | `/admin/monitoring` | Opens **Federation status**: how each federated repository keeps in sync with its members, with lag and failed binary tasks. |
| **Service status** | `/admin/monitoring/services` | Whether the platform is up and ready, and the state of each service on each node. |
| **Storage** | `/admin/monitoring/storage` | Binaries, file-store usage and the space each repository takes. |
| **System logs** | `/admin/monitoring/logs` | Follow a log file of a server node as it is written. |
| **Support bundles** | `/admin/monitoring/support` | Create and download archives of configuration, system information, logs and a thread dump. |

The **Dashboard** keeps its 24-hour history in the memory of each server: it starts empty after a restart and shows only the traffic of the server you are connected to. For longer periods, or several servers together, scrape `/metrics` with Prometheus and import the Grafana dashboard from `deploy/grafana/arsenal-overview.json`; see `docs/operations/metrics.md` in the repository.

**System logs** and **Support bundles** appear only when the server provides the matching endpoints.

The legacy backend records audit actions in its database (`GET /api/v1/admin/audit`) and can also write them to stdout as structured records for a SIEM. Set `AUDIT_STREAM=stdout` to enable that, and `LOG_FORMAT=json` for structured diagnostics. The web client has no audit screen.
