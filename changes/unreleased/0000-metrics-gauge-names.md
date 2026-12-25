---
section: Deprecated
issues: [#0000]
---
- **The gauges `ak_artifacts_total`, `ak_repositories_total` and `ak_users_total` are renamed to `ak_artifacts`, `ak_repositories` and `ak_users`** (#0000). The Prometheus naming rules reserve `_total` for counters, and OpenMetrics and OTLP conversions treat it as one. Both names are exported for this release; move dashboards and alerts to the new names before the old ones are removed.
