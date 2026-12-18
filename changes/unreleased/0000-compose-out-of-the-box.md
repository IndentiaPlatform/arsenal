---
section: Changed
issues: [#0000]
---
- **`docker compose up -d` now starts a complete stack with nothing to configure first** (#0000). The compose file bundles the IndentiaDB trial image, generates the JWT and webhook secrets on the first start, and serves the in-repo web UI from a single Caddy image (`docker/Dockerfile.web`) on ports 30080 and 30443. Images that are not published for your `ARSENAL_VERSION` are built from the checkout. `ARSENAL_VERSION` replaces `ARTIFACT_KEEPER_VERSION` and `ARTIFACT_KEEPER_WEB_VERSION`. Set `ARSENAL_SUBNET` when the default `172.30.0.0/24` collides with an existing Docker network; the trusted-proxy CIDR follows it.
