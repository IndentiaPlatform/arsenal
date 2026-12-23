---
section: Fixed
issues: [#38]
---
- **Promoting an artifact whose bytes already have an accepted finding in the target keeps its scan verdict** (#38). The duplicate decision was reported as a database error, so the copy arrived as never scanned and a policy that blocks unscanned artifacts refused it.
