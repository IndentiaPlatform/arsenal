---
section: Added
issues: [#0000]
---
- **Access v1 projects** (#0000). `POST /access/api/v1/projects` creates a project (`201`) and echoes the defaults: no storage quota (`-1`), `soft_limit:false`, quota mails on and every `admin_privileges` flag granted. `GET`, `PUT` (merges the given fields) and `DELETE` (`204`) work on `/access/api/v1/projects/<key>`, and `GET /access/api/v1/projects` lists them. Project keys must start with a lowercase letter, contain only lowercase letters, digits and `-`, and be 2 to 32 characters long (`400`); a taken key is `409`. A project that still holds repositories cannot be deleted (`400`, naming them). `GET /access/api/v2/projects` needs `role_name` (`400` without it) and lists the projects in which the caller holds that role. Every route is admin-only for now.
