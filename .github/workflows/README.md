# Workflows

## Parked: `.yml.disabled`

These were built around `artifact-keeper/artifact-keeper-test`,
`-api` and `-iac` — separate repositories of the upstream project, which this
fork does not have. They call reusable workflows and check out repositories that
belong to Artifact Keeper, and their gates and signatures are pinned to that
project's identity, so they cannot run here as written:

| File | Depends on |
|---|---|
| `release.yml` | `artifact-keeper-test` (the release gate is a called workflow) |
| `release-candidate.yml` | `artifact-keeper-test`, `artifact-keeper-iac` |
| `nightly-release-gate.yml` | `artifact-keeper-test` |
| `release-gate-rehearsal.yml` | `artifact-keeper-test` |
| `ami-build.yml` | `artifact-keeper-iac` |
| `mesh-e2e.yml` | `artifact-keeper-iac` |
| `sync-openapi-spec.yml` | `artifact-keeper-api` |

GitHub only picks up `*.yml` and `*.yaml`, so `.yml.disabled` is inert. Porting
one means giving it an Arsenal-owned equivalent of the repository it needs, then
renaming the file back.

The remaining workflows are self-contained. Note that Actions is currently
disabled for this repository, so none of them run yet.
