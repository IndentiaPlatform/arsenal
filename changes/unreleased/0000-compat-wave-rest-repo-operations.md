---
section: Added
issues: [#0000]
---
- **More Artifactory repository operations: npm layout migration jobs, docker parent manifests, NGC caller info, Terraform reindex, the legacy Ansible Galaxy role API on remotes, project-scoped consumers and the replication size budget** (#0000). These are the routes:
  - `POST /api/v1/migrations/npm/repositories/<r>/migrate|resume` runs a migration job for each repository. With `enforceLayout` on (the default), an npm tarball outside the canonical layout is stored as a plain file and never becomes a package version.
  - `POST /api/docker/<r>/v2/parentManifests` lists the manifest lists that reference a tag's digest.
  - `POST /api/nimmodel/<r>/auth/v3/keys/get-caller-info` is forwarded to the NGC upstream.
  - `POST /api/terraform/<r>/reindex` answers that the reindex is scheduled.
  - Ansible remotes serve `api/` discovery and the proxied `api/v1/roles` API, with download URLs rewritten through the repository.
  - `projectScopedConsumers` answers an empty list.

  Other changes:
  - A replication configuration whose patterns and metadata exceed about 1848 characters is refused with `413`.
  - npm audit through a local repository answers `404` "Repo <r> does not support npm audit".
  - The OAuth `loginRequest`, `authorize` and `loginResponse` probes answer as on an instance with no OAuth providers.
  - A PyPI JSON simple-index request is answered as HTML, because the JSON form is off as on the original.
