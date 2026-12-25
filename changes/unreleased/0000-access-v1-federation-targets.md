---
section: Added
issues: [#0000]
---
- **Access federation targets can be registered, changed and removed** (#0000). An admin can call `POST /access/api/v1/system/federation` with `{name, url}`, `PATCH .../<name>`, `DELETE .../<name>` and `PUT .../<name>/full_broadcast`. A body without a name and URL gets `400`. A URL that the outbound URL policy refuses, or that does not answer the Access ping, also gets `400`, and nothing is stored. A taken name gets `409`. An unknown target gets `404` on `PATCH`/`DELETE` and `304` on `full_broadcast`. This deployment never syncs Access data to a target, so `full_broadcast` on a registered target answers `204` and does nothing. Every change writes an audit row.
