---
section: Added
issues: [#0000]
---
- **AQL `.transitive()`, `stat.remote_*` fields, virtual-repository and remote-cache keys, and the property searches `jf` uses for build-info checksums** (#0000). `.transitive()` is validated with the original's five refusals. On a virtual repository it also answers exact-path hits from the remote members, which are fetched and cached on the way. `stat.remote_*` fields are accepted in `.include` with empty values, and an unknown `stat.*` field answers `400`.

  A virtual repository key now expands to its members, with remotes as `<remote>-cache`. A `<remote>-cache` key returns the cached files, and `@npm.name`/`@npm.version` searches include cached npm tarballs. On a Conan repository, a path in the Conan v2 layout also matches the native layout. As a result, `jf npm|pnpm|yarn|pipenv|conan` build-info now records dependency checksums and artifacts.
