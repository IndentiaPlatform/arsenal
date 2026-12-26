---
section: Fixed
issues: [#32, #33, #34, #35]
---
- The smoke, mesh, and OCI test stacks start disposable IndentiaDB Community Edition databases, and CI loads the backend archive from a job-local path (#32, #33, #34, #35). The mesh test applies its retroactive sync labels through the current API. The OCI S3 test uses a disposable Garage bucket.
