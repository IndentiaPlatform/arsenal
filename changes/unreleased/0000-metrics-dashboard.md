---
section: Added
issues: [#0000]
---
- **A built-in metrics dashboard, and a Grafana dashboard for your own monitoring** (#0000). **Administration › Dashboard** (`/admin/monitoring/dashboard`) shows requests per minute, the 5xx error rate, p95 latency, open connections, downloads, uploads, failed sign-ins, security scans, storage against its quota, artifacts, users, the database pool and the scan queue, with charts of requests and errors, latency, transfers and storage over the last 24 hours. It reads the new admin-only `GET /api/v1/admin/metrics/summary`, backed by one reading a minute of the server's own metrics kept in memory (per server, empty after a restart). For long-term and fleet-wide monitoring, `deploy/grafana/arsenal-overview.json` is a ready-made Grafana dashboard over the scraped `/metrics`, and `docs/operations/metrics.md` covers scraping, OTLP push and suggested alerts.
