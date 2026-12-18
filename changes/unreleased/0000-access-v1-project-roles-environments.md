---
section: Added
issues: [#0000]
---
- **Access v1 project roles and project environments** (#0000). `GET /access/api/v1/projects/<key>/roles` lists the global roles followed by the project's own roles. `POST` creates a project role, which must have `type:"CUSTOM"` (`201`). `GET`, `PUT` and `DELETE` on `.../roles/<role>` read, replace (`200`) and delete (`204`) it, and deleting a role removes it from the project's members. A global role cannot be changed or deleted through a project (`400`). `GET .../environments` lists the global environments followed by the project's own. `POST` creates one, and its name must start with `<key>-` (`400` otherwise). `POST .../environments/<env>/rename` takes `new_name`, and `DELETE` answers `204`. Every route is admin-only for now.
