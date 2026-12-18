---
section: Added
issues: [#0000]
---
- **Access v1 global environments** (#0000). `GET /access/api/v1/environments` lists the built-in `DEV` and `PROD` and every custom global environment. `POST` creates one (`201`, a taken name `409`), `POST .../<e>/rename` with `new_name` renames it and the roles that name it follow, and `DELETE` removes it (`204`). Built-in environments cannot be renamed or deleted (`403`), and an environment a role still names cannot be deleted (`409`). `GET /access/api/v1/config/environments` answers the global and per-project environment limits. Writes are admin-only.
