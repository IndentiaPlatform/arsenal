---
section: Fixed
issues: [#38]
---
- **A recorded artifact origin can no longer be cleared, and day-based counts include the last day** (#38). On the IndentiaDB store an update that set `origin` to nothing slipped past the rule that keeps it. A `::date` cast was ignored, so the download trend left out every download on the last day of its range. Restoring a backup of an RPM repository with `repodata_depth` set was refused because of that field, and a missing reference is now reported in PostgreSQL's words.
