---
section: Added
issues: [#0000]
---
- **Access v2 permissions API over the existing permission targets** (#0000). `POST /access/api/v2/permissions` creates a permission (`201`, duplicate names `409`). `GET` lists them as a page controlled by `limit` and `cursor`, `GET` and `DELETE` read and remove one, and `GET|PUT|PATCH|DELETE /access/api/v2/permissions/<name>/<artifact|build|release_bundle>` work on one resource. A permission made here is the same target `/artifactory/api/v2/security/permissions/<name>` serves, and it is enforced the same way. All targets of one resource must share the same include and exclude patterns, and the `destination` and `pipeline_source` resources are refused with `400`.
