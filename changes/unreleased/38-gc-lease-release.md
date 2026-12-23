---
section: Fixed
issues: [#38]
---
- **A storage delete that fails no longer blocks uploads of the same content for 15 minutes** (#38). GC got back the lease from before its own claim, so it could not release it afterwards and the upload was refused with a 503. `RETURNING` now shows the values that a table's own rules set.
