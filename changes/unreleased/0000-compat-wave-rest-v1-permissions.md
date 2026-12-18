---
section: Added
issues: [#0000]
---
- **Classic v1 permission targets (`/artifactory/api/security/permissions`)** (#0000). `PUT|GET|DELETE /api/security/permissions/<name>` and the `[{name, uri}]` list read and write the `repo` section of the v2 target of the same name. They share its validation and grant sync, so v1 and v2 never disagree. v1 bodies keep their comma-separated patterns (default `**`, exclude `""`) and single-letter actions. The built-in `Anything` and `Any Remote` targets are seeded without principals, so they grant nothing until an admin adds some.
