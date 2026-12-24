# Metrics: the built-in dashboard, Prometheus and Grafana

Arsenal records its metrics in Prometheus format. You can read them in three
ways:

| Where | What you get | History |
| --- | --- | --- |
| **Dashboard** in the web UI (`/admin/monitoring/dashboard`) | The headline figures of the server you are connected to, with charts | 24 hours, in memory, per server |
| Prometheus scraping `/metrics` | Every series, for your own Prometheus, Mimir or Grafana Alloy | As long as your Prometheus keeps it |
| OTLP push (`OTEL_METRICS_EXPORTER=otlp`) | The same instruments, pushed to an OpenTelemetry collector | As long as your backend keeps it |

## The built-in dashboard

**Administration → Dashboard** shows, for the server that answers:

- **Traffic:** requests per minute, the share of 5xx responses, p95 latency and
  open connections, over the last five minutes.
- **Activity:** downloads, uploads, failed sign-ins and security scans in the
  last hour.
- **Capacity:** storage used against the storage quota, artifacts and
  repositories, users, the database pool and the scan queue.
- **Charts** of requests and errors, p95 latency, downloads and uploads, and
  storage, one point per minute for the last 24 hours.

The page reads `GET /api/v1/admin/metrics/summary` (administrators only) every
30 seconds. The backend takes one reading of its own metrics a minute and keeps
24 hours of them in memory. That history starts empty after a restart, and with
several replicas each one reports only its own traffic. For longer periods or a
whole fleet, use Prometheus and the Grafana dashboard below.

## Scraping with Prometheus

Two endpoints serve the same text:

| Endpoint | Authentication | Use it for |
| --- | --- | --- |
| `GET /metrics` on `METRICS_PORT` | None | Prometheus, Alloy and other scrapers (recommended) |
| `GET /api/v1/admin/metrics` on the API port | Administrator | A one-off look; a scraper would need an admin token |

Set `METRICS_PORT` (for example `9091`) to start the metrics-only listener. It
has no authentication, so keep it on an internal network: bind it with
`METRICS_BIND_IP` to an internal address, or let only your monitoring network
reach the port. Do not use `9090`, the default gRPC port.

In the bundled `docker-compose.yml` the backend shares the network namespace of
the `indentiadb` service, so a published metrics port goes on that service:

```yaml
services:
  indentiadb:
    ports:
      - "127.0.0.1:9091:9091"
  backend:
    environment:
      METRICS_PORT: "9091"
```

A Prometheus scrape job:

```yaml
scrape_configs:
  - job_name: arsenal
    static_configs:
      - targets: ["arsenal-backend:9091"]
```

## Pushing over OTLP

If you already run an OpenTelemetry collector or Grafana Alloy, the backend can
push instead:

```bash
OTEL_EXPORTER_OTLP_ENDPOINT=http://alloy:4317
OTEL_METRICS_EXPORTER=otlp
OTEL_LOGS_EXPORTER=otlp       # optional: logs with trace ids, next to stdout
OTEL_SERVICE_NAME=arsenal
```

Traces are exported as soon as the endpoint is set. The variables and protocols
are described in [logging.md](logging.md).

## The Grafana dashboard

[`deploy/grafana/arsenal-overview.json`](../../deploy/grafana/arsenal-overview.json)
is a ready-made dashboard for the scraped metrics. In Grafana, open
**Dashboards → New → Import**, upload the file, and pick your Prometheus data
source. It has:

- **Overview:** requests per second, 5xx error rate, p95 latency, storage
  against the quota, artifacts, and failed sign-ins in the last hour.
- **HTTP:** responses by status class, p50/p95/p99 latency, the ten slowest
  routes and the routes with the most 5xx responses.
- **Activity:** downloads and uploads by format, security scans, failed
  sign-ins by reason, rate-limit rejections and the proxy cache hit ratio.
- **Capacity:** storage against the quota, the database pool and the scan
  queue.

The `instance` variable selects one or more servers.

## Suggested alerts

| Alert | PromQL | For |
| --- | --- | --- |
| Many server errors | `sum(rate(ak_http_responses_total{status=~"5.."}[5m])) / sum(rate(ak_http_responses_total[5m])) > 0.05` | 10m |
| Slow responses | `histogram_quantile(0.95, sum by (le) (rate(ak_http_request_duration_seconds_bucket[5m]))) > 2` | 15m |
| Storage nearly full | `ak_storage_used_bytes / ak_storage_quota_bytes > 0.85 and ak_storage_quota_bytes > 0` | 30m |
| Sign-in attack | `sum(increase(ak_auth_failures_total[10m])) > 100` | 0m |
| Database pool exhausted | `ak_db_pool_connections_active / ak_db_pool_connections_max > 0.9` | 10m |
| Replication falling behind | `max by (peer) (ak_peer_sync_tasks{status="pending"}) > 500` | 1h |
| Replication gave up | `max by (peer) (ak_peer_sync_tasks{status="failed"}) > 0` | 15m |
| Scan backlog | `max(ak_scan_queue_oldest_pending_seconds) > 1800` | 15m |

## Conventions

- Every metric has a `# HELP` text, and counters without labels are exported at
  0 from startup, so `rate()` and alerts on missing data behave from the first
  scrape. The catalogue is `backend/src/services/metrics_catalog.rs`; a test
  fails when a metric is recorded without an entry there.
- Counters that carry labels (a repository, a format) only appear once their
  first event has happened, because their label values are not known before.
  Wrap them in `sum(...) or vector(0)` where an empty result would be wrong.
- HTTP series are labelled with the route template (`/api/v1/repositories/{key}`),
  never the raw path, and unmatched paths share the value `unmatched`, so the
  number of series stays bounded.

### Renamed gauges

`ak_artifacts_total`, `ak_repositories_total` and `ak_users_total` are gauges,
and the Prometheus naming rules reserve `_total` for counters. They are now
`ak_artifacts`, `ak_repositories` and `ak_users`. The old names are still
exported for one release; move dashboards and alerts to the new names.

### `ak_storage_used_bytes`

With a storage quota set (`STORAGE_QUOTA_BYTES`), `ak_storage_used_bytes` is
the usage ledger: hosted, proxy-cache and OCI bytes, the figure the quota is
enforced on. Without a quota it is the size of the live artifacts. The size of
the live artifacts is always available as `ak_artifact_bytes`. Before this
change both figures were written to `ak_storage_used_bytes` when a quota was
set, so the gauge jumped between them.
