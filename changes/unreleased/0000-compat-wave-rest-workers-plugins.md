---
section: Added
issues: [#0000]
---
- **The Workers event catalogue (`GET /artifactory/api/v1/workers/events`, `GET /access/api/v1/workers/events`) and the "user plugins disabled" answers of `/artifactory/api/plugins`** (#0000). Authenticated callers get the 36 Artifactory events, each with a description, a TypeScript sample and the payload documentation. The data is embedded from `compat/workers/catalogue.json`. The Access route refuses Basic authentication and tokens without the `internal:worker:x` scope.

  `api/plugins`, `plugins/download/<name>`, `plugins/build/staging/<strategy>` and `plugins/build/promote/...` answer `400` "Plugin infrastructure is disabled." with the original's validation answers in front: an empty build name, and `403` for an unknown build. No workers run yet: `/worker` stays absent. `jf agent skills publish` with a signing key now logs that evidence requires an Enterprise+ licence (the evidence subject route answers `403`). `install` looks the skill's evidence up through `POST /onemodel/api/v1/graphql` (bearer only), which is served from the evidence store.
