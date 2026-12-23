---
section: Changed
issues: [#0000]
---
- **The compose stack runs a pinned IndentiaDB build instead of the expiring trial image** (#0000). `docker-compose.yml` now starts `ghcr.io/indentiaplatform/indentiadb` at commit `d4158d123e6e58f2fcc262f6366ffe9a2c65f64f`, so every `docker compose up` runs the same database build. It is the IndentiaDB Community Edition, published for amd64 and arm64. Set `INDENTIADB_IMAGE` to use another build or a mirror; `INDENTIADB_TRIAL_VERSION` is no longer read.
