---
section: Changed
issues: [#0000]
---
- **The compose stack runs a pinned IndentiaDB build instead of the expiring trial image** (#0000). `docker-compose.yml` now starts `ghcr.io/indentiaplatform/indentiadb` at commit `e3232f8a2a4dcc919aa2b1eec7df26adbb52a3a9`, so every `docker compose up` runs the same database build. Set `INDENTIADB_IMAGE` to use another build or a mirror; `INDENTIADB_TRIAL_VERSION` is no longer read.
