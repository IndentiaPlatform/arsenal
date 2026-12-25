---
section: Added
issues: [#0000]
---
- **The Access v2 user API reports `effective_admin` and pages its list with `limit` and `cursor`** (#0000). `GET`/`POST`/`PATCH /access/api/v2/users[/<name>]` now include `effective_admin`, true for an admin or a member of a group with admin privileges. `GET /access/api/v2/users?limit=N` answers at most N entries plus a `cursor` when more follow; passing that `cursor` back continues after the last entry.
