---
section: Added
issues: [#0000]
---
- **Artifactory clients probing services Artifact Keeper does not run now get the original's answers instead of `401 Authentication required` or `Repository not found`** (#0000). Top-level paths such as `/pipelines`, `/insight`, `/mc`, `/grid`, `/bridge-*`, `/ml`, `/profiling` and `/docs/swagger` used to fall through to the package routes, so tools that check for these services took a wrong branch.

  `/pipelines/api/v1/...` answers `502`; Pipelines, Insight, Mission Control, Grid, Bridge and the profiling and docs paths answer the router `404`. The JFrog ML / AI Catalog paths answer an empty `401` (MCP registry) or `404`. `/jfbus` checks the caller like the original: `401` without a bearer token or with an invalid one, `403` with the required scopes listed when a valid token lacks them. Package reroute answers `403` "not available under the current license or entitlement", and npm web login (`-/v1/login`) answers `401`. The Xray License Studio write routes check the licence name against an embedded SPDX list and answer `404` for an unknown component; no Xray component index exists, so nothing is stored. Access tokens now carry the requested scope as a `scp` claim, which the JFBus scope check reads.
