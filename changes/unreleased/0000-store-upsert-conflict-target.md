---
section: Fixed
issues: [#0000]
---
- **Saving a Nexus repository configuration no longer fails with "UNIQUE constraint failed: nexus_repo_config.name_lower"** (#0000). `INSERT ... ON CONFLICT (target) DO UPDATE` on the IndentiaDB store took the first unique key the new row collided on, in the table's key order, so a row that matched its existing row on both its target and another unique key was refused. As in PostgreSQL, the conflict target is now checked first: a collision on it takes the `DO` action, and any other collision is still a violation.
