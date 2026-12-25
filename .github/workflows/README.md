# Workflows

Actions is currently disabled for this repository, so none of these run yet.

## Still coupled to the upstream project

Seven workflows reach for repositories of the Artifact Keeper project, which
this fork does not have. They call reusable workflows or check out those
repositories, and their gates and signatures are pinned to that project's
identity, so they cannot work here as written:

| Workflow | Needs |
|---|---|
| `release.yml` | `artifact-keeper-test` — the release gate is a called workflow |
| `release-candidate.yml` | `artifact-keeper-test`, `artifact-keeper-iac` |
| `nightly-release-gate.yml` | `artifact-keeper-test` |
| `release-gate-rehearsal.yml` | `artifact-keeper-test` |
| `ami-build.yml` | `artifact-keeper-iac` |
| `mesh-e2e.yml` | `artifact-keeper-iac` |
| `sync-openapi-spec.yml` | `artifact-keeper-api` |

Porting one means giving it an Arsenal-owned equivalent of the repository it
needs.

### Also coupled: the end-to-end proof process

`scripts/ci/check-e2e-proof.py` carries
`DEFAULT_TEST_REPO = "artifact-keeper/artifact-keeper-test"` and accepts
`E2E: artifact-keeper-test#N` / `Gate: artifact-keeper-test#N` lines, and
`CONTRIBUTING.md` documents that process. The gate tiers those lines point at
live in the upstream test repository, so the process has to be redesigned around
whatever carries Arsenal's end-to-end tiers before either can change.

Everything else is self-contained.

### Why these files are not renamed or commented out

`backend/src/config.rs` reads `release.yml` and `docker-publish.yml` at compile
time with `include_str!`, and the release scripts and their self-tests name
several of the others by filename. Moving them out of the way — to `.disabled`,
say — breaks the build and the test suite instead of decoupling anything. The
coupling is listed here rather than hidden in a rename.

## What is already decoupled

- The cosign identity regexes and the `github.repository` conditions name
  `IndentiaPlatform/arsenal`.
- The `ghcr.io/artifact-keeper/ci-mirror/*` images are their public upstreams
  (`alpine`, `python`, `node`, `rust`, `minio/mc`, `minio/minio`).
- Not yet decoupled: the scanner adapter's trivy stage still pins
  `ghcr.io/artifact-keeper/trivy` (v0.76.0-r5) by digest. That image carries
  dependency patches no upstream Trivy release has, and the digest exists only
  there: renaming it to `aquasecurity/trivy` left a `FROM` nothing could pull.
  Replacing it needs our own rebuild under `ghcr.io/indentiaplatform/`.
- `ghcr.io/indentiaplatform/arsenal-*` is where this project's own images go.
