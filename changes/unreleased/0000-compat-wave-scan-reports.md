---
section: Added
issues: [#0000]
---
- **Xray-compatible reports (`/xray/api/v1/reports/...`)** (#0000). Vulnerability, licence, operational-risk, violation and CVE-search reports can be created over repositories, builds and patterns, with the original's validation texts, including the check that a cron schedule fires at most once a day. They run in the background (`pending`, `running`, then `completed`, `aborted` or `failed`; an abort sent while pending or running wins) and resume after a restart. The details, spec, list, v1/v2 content with their per-version filters, `vulnerabilitiesFiltersCount` and delete are served. Export is a zip of JSON, CSV or a minimal PDF. v2 violation content is grouped by issue and policy set, with `active_count`/`ignored_count`. A non-admin gets `403`.
