---
section: Added
issues: [#0000]
---
- **Property change events** (#0000). Setting properties through `PUT /artifactory/api/storage/<repo>/<path>?properties=k=v1,v2` raises `artifact_property.added` once per item and key, recursively on a folder. `DELETE ...?properties=k` raises `artifact_property.deleted` only for the keys it actually removed. Each event carries the item (`repo_key`, `path`, `name`, plus `sha256`/`size` for a hosted file), `property_key` and `property_values`, and is matched on the repository like the artifact events.
