---
section: Fixed
issues: [#0000]
---
- **`/api/v1/packages` and the package version list no longer time out while counting downloads** (#0000). Each version's download count (#5346) was a correlated subquery over the artifacts with the version's digest or its name and version, evaluated per version against every artifact of the registry: one 50-package page (2,392 versions) used more than 8 minutes of CPU and the request ended in a 503. The counts now come from five set-based reads over the whole page, joined in the backend; the same page answers in about 2 s. A version's count, the untracked (`null`) remote case and a package's total over its versions are unchanged, and a file matched both by digest and by name still counts once.
