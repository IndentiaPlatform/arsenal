---
section: Added
issues: [#0000]
---
- **WebDAV `PROPFIND` on `/artifactory/<repo>/<path>`, and Artifactory's deploy path-character checks** (#0000). `PROPFIND` with `Depth: 0` or `1` answers `207` `D:multistatus` from the same view as the storage API, with the same visibility. Each item lists its href, its resource type, and for files the length and last-modified date. `LOCK`/`UNLOCK` stay `405`.

  A `PUT` whose path contains `|`, `*`, `?` or `"` now answers `400` "Invalid path. '<c>' is not a valid name character: <repo>/<path>", and one with a slash after a space answers `400` "Path cannot have a slash after a space". Before this, such files were stored, and Artifactory clients could not address them afterwards.
