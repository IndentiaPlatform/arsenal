---
section: Security
issues: [#38]
---
- **Force-unlocking a Terraform state now needs delete permission on the backend repository** (#38). Breaking a lock held by someone else was allowed with write permission alone. Locking a state and releasing your own lock still need write.
