---
section: Fixed
issues: [#0000]
---
- **A list request no longer fails with a 500 when it lands in the middle of a commit** (#0000). With `ARSENAL_STORE_SNAPSHOT_READS=1` a read could see the registry between two revisions; it now waits for the commit instead.
