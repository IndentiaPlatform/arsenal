---
section: Added
issues: [#0000]
---
- **`jf rt build-discard` works against the Artifactory compatibility layer** (#0000). `POST /artifactory/api/build/retention/<name>` was refused with `405`, so CI jobs that trim old build runs failed. It now discards in one shot: runs listed in `buildNumbersNotToBeDiscarded` always survive and are not counted, of the others the `count` newest are kept and runs started before `minimumBuildDate` are removed, and `deleteBuildArtifacts` also deletes the discarded runs' artifacts under the same checksum and permission rules as `DELETE api/build/<name>?artifacts=1`. A `count` below 1 answers `400`. Retention is not stored as a policy, so later publishes are not trimmed.
