---
title: Health checks and logs
description: Probe the IndentiaDB runtime and find out what it writes to its logs.
order: 9
---

# Health checks and logs

## Probes

All probes are unauthenticated. Call them on `127.0.0.1` and the API port, because the API only listens on loopback.

| Path | Answer | Use it for |
| --- | --- | --- |
| `/health` | `200` while the process serves requests. It does not contact IndentiaDB. | Liveness. |
| `/readyz` | `200` when IndentiaDB answers and holds data for this tenant; `503` otherwise. | Readiness, and a check after start-up or an upgrade. |
| `/artifactory/api/system/ping` | `200` with the text `OK`. | Clients that expect a ping endpoint. |

`/readyz` runs one query against IndentiaDB. With `ARSENAL_CATALOG` set it looks for that catalog revision; without it, it looks for at least one account. A new tenant without accounts therefore stays at `503` until you create the first one with `node registry/cli.mjs account admin`.

```sh
curl -fsS http://127.0.0.1:8080/health
curl -fsS http://127.0.0.1:8080/readyz
```

### Container image

The legacy container image `ghcr.io/indentiaplatform/arsenal-backend` has a `HEALTHCHECK` that runs `arsenal healthcheck`. That command fetches `/health` on the port from `BIND_ADDRESS` (default 8080). You can pass a full URL, for example `arsenal healthcheck http://127.0.0.1:8080/readyz`.

## Logs

The IndentiaDB runtime logs very little. Know what to expect so you do not look for logs that are not there.

| Process | Output |
| --- | --- |
| API | One start-up line on stderr: `Arsenal IndentiaDB listening on http://127.0.0.1:8080`. Configuration errors stop the process with a message on stderr. There are no request logs. |
| Worker (`worker`) | `IndentiaDB job processing unavailable, retrying` on stderr when it cannot reach IndentiaDB or job processing fails unexpectedly. It retries every two seconds. |
| CLI commands | Results as JSON on stdout; errors as one line on stderr with a non-zero exit code. |

Request logs come from your reverse proxy. Take care with them:

- Redact `/huggingface/*/arsenal-lfs/*` paths. They contain one-time upload tickets.
- Do not log `Authorization` or `Cookie` headers.

Job results and container activity are not in a log file. Look at them in the app instead: **Jobs** at `/admin/jobs`, and **Usage logs** at `/usage-logs`. See [Monitoring and audit](/docs/administration/monitoring-and-audit).

> **Note:** The IndentiaDB runtime has no metrics endpoint and no tracing. Watch it through the probes, the proxy logs and your process manager.

## Legacy compatibility backend

The legacy backend writes structured logs (`LOG_FORMAT`), can stream audit events (`AUDIT_STREAM`) and exposes metrics and readiness probes of its own. See `docs/operations/logging.md` and `docs/operations/health-probes.md` in the repository. None of this applies to the IndentiaDB runtime.
