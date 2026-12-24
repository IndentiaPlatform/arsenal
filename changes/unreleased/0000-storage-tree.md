---
section: Added
issues: [#0000]
---
- **The repository overview shows files and size per repository, and a tree of them per folder** (#0000). The admin repository list has Files and Size columns, and a List / Tree toggle (`layout=tree`) shows files, size and stored size per package type, repository and folder, three levels deep with 25 children per folder, under a strip of totals. The counts come from the new admin endpoint `GET /artifactory/api/v1/storage/tree` (`depth`, `limit`, `repo`, `refresh`), which builds the rollup from the live artifacts in keyset pages of 5,000, so no statement holds the store for long, keeps it in memory, and answers a rollup older than five minutes at once while it rebuilds in the background. OCI manifests show as image and tag. Size counts a layer that several images share once per image; stored size counts each stored object once.
