---
section: Fixed
issues: [#0000]
---
- **Several `jf` CLI flows now produce the same results as against Artifactory** (#0000):
  - `api/npm/auth` no longer sends `always-auth` and `email`, which the CLI copied into the temporary `.npmrc`.
  - `gem push` stores the gem at `<repo>/gems/<file>.gem`.
  - Hugging Face uploads use the `.jfrog_huggingface_<kind>_info.json` name and an ISO-8601 revision folder. `snapshot_download` lists the revision's files through `api/models/<id>/tree/<rev>`.
  - `jf agent skills list` and `search` are served by the skills catalogue and search routes.
  - Agent plugins carry their `plugin.json` description as `agentplugins.description`.
  - PSResourceGet gets the original's `401` from the NuGet V3 service index for an anonymous caller.
  - `api/build?project=<k>` keeps a project's build runs in their own `<k>-build-info` partition.
  - A `build` permission section grants read on that build's runs, including through `api/storage/artifactory-build-info`. A hidden run answers `403`, and the read-only delete refusal uses the original's text.

  `GET /api/v1/uploads/config` answers `{"supported":false}`, so the CLI falls back to a single `PUT`.
