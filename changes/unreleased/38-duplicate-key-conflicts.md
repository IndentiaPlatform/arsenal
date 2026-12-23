---
section: Fixed
issues: [#38]
---
- **Creating something that already exists answers 409 again instead of 500** (#38). The IndentiaDB store worded a duplicate key differently from PostgreSQL, so the checks for repositories, users, groups, projects, plugins, permissions, service accounts and peers did not recognise it.
