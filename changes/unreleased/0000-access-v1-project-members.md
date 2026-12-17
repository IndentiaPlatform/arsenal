---
section: Added
issues: [#0000]
---
- **Access v1 project members** (#0000). `PUT /access/api/v1/projects/<key>/users/<user>` and `.../groups/<group>` with `{name, roles:[...]}` make a user or group a project member, or replace its roles. Each role must be a global role or one of the project's own roles (`400` otherwise). `GET` on the same path answers `{name, roles}`, and `GET .../users` and `.../groups` answer `{members:[{name, roles}]}`. `DELETE` answers `204`. Reading or deleting a non-member answers `404`. Every route is admin-only for now.
