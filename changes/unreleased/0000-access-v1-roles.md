---
section: Added
issues: [#0000]
---
- **Access v1 global roles** (#0000). `GET /access/api/v1/roles[/<r>]` lists the built-in `Project Admin` (`ADMIN`) and predefined roles (Developer, Contributor, Viewer, Release Manager, Security Manager, Application Admin, Model Developer, Model Governor) with their environments and actions. `POST`, `PUT` and `DELETE` manage `CUSTOM_GLOBAL` roles. Actions must be the advanced wire names (`READ_REPOSITORY` .. `BIND_APPLICATION`): an unknown name, a UI grouping such as `WRITE_ARTIFACT`, another role type or an unknown environment gets `400` and creates nothing. A taken name gets `409`. Built-in roles cannot be changed or deleted (`400`). All role routes are admin-only.
