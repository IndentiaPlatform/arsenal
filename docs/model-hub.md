# Model hub on IndentiaDB

Use the native `arsenal-indentiadb` HTTP service or the combined binary with
`ARSENAL_RUNTIME=indentiadb`. See [runtime setup](indentiadb.md) for tenant,
account, BWS and storage configuration. Serve the built web app with SPA
fallback and forward `/api/`, `/artifactory/`, `/access/` and `/huggingface/`
to the backend on the same HTTPS origin. Forward the original Host. The web
bundle is built separately. This feature is independent of the legacy API,
the small Node-only fallback, external evaluators and any running MatrixHub
instance once a model has been synchronized.

## Import and release

Set the non-secret service configuration on the server. An example for
`ARSENAL_MODEL_SOURCES` follows.

```json
[
  {"name":"MATRIX","endpoint":"https://models.example.org","authenticated":true}
]
```

Names consist of uppercase ASCII letters, digits and underscores. Use the
base of the HF API, without a model path, query, embedded credentials or
fragment. HTTPS is required except for loopback tests. For this example
inject `ARSENAL_MODEL_TOKEN_MATRIX` into the native process with BWS. Give
the upstream identity read access only to projects approved for import.
For a public source, omit `authenticated`. An optional `cdn` array allows
exact HTTPS origins for redirects. Requests to other origins never receive
the configured bearer token. Use network egress controls as well. Bad
configuration disables imports. No token is stored in the browser, sync
records or model manifests.

1. Open **Administration → Model hub** at `/admin/models` as an administrator.
   Choose a source, enter the MatrixHub project and model as `org/name`,
   choose a branch, tag or lowercase 40-hex commit, and select the target
   Arsenal repository key. Use a dedicated repository with explicit grants.
2. Start the sync. Arsenal resolves the revision once, checks the recursive
   tree against the model's sibling list, and downloads only pinned paths.
   Git object IDs are verified for regular files and SHA-256 for LFS objects.
   The logical snapshot includes every file. Missing or unsupported entries
   fail the import. Staged bytes alone are inaccessible through the model API.
3. Review the endpoint, commit, file digests, metadata and evidence.
   Release only after independently checking provenance, license and suitability.
   The first release makes the model visible to readers. Later releases move
   `main`. Revoking its current target makes `main` unavailable until a
   version is explicitly released again. Other released commits remain
   accessible by their own hashes. Existing client downloads and local
   caches cannot be recalled.
4. Configure clients with `HF_ENDPOINT=https://arsenal.example.org/huggingface/models`
   for repository `models`. Inject an Arsenal reader credential in
   `login:key` form as `HF_TOKEN` through BWS. Keep the upstream token separate.
   Prefer the exact commit shown on the release.

```sh
bws run -- hf download team/model --revision "$MODEL_COMMIT"
```

## Control API

All endpoints below are relative to `/api/v1/models` and use the native
service's authenticated session or Arsenal bearer account. Send JSON for POST.

| Request | Access and effect |
|---|---|
| GET /sources | Admin. Returns source aliases, endpoints and credential mode. |
| POST /sync | Admin. Send `{"repository":"models","source":"MATRIX","model":"team/model","revision":"main"}`. Returns 202 with a job ID. |
| GET /sync/{id} | Admin. Poll until completed, failed or cancelled. Progress includes logical bytes, completed files, reused files and a snapshot ID on success. |
| DELETE /sync/{id} | Admin. Cancel a running transfer. Publication already in progress returns 409. |
| GET /catalog/{repository} | Read. Returns version summaries. Non-admins see released versions only. |
| GET /snapshots/{id} | Read. Includes manifest, import metadata, decisions and report references. |
| GET /snapshots/{id}/manifest | Read. Hash the raw response bytes with SHA-256. Compare with the catalog digest and X-Checksum-Sha256. |
| POST /snapshots/{id}/decision | Admin. Send `sha256`, `state` (released or revoked) and `expected_decisions` (current decision count). On 409 reload and review the current state. |
| POST /snapshots/{id}/evidence | Read and write. Attach an advisory evaluation report by digest. |

### Optional Fabrica integration

Fabrica or another evaluator can poll the catalog, select a released snapshot,
verify its manifest and retrieve individual files at the exact commit. Treat
the snapshot SHA-256 as the artifact input to an evaluation. Runtime settings,
tools, datasets and task scope belong in the evaluator's own report. Record
that report in the evaluator's storage, then attach its digest to the snapshot.

```json
{
  "profile": "code-review-v1",
  "sha256": "<64 lowercase hex characters from the Arsenal catalog>",
  "report_sha256": "<64 lowercase hex characters from the evaluator>"
}
```

Use a dedicated account with repository read for consumption. Add repository
write only if attaching evidence. This grant also permits ordinary artifact
writes, so isolate the repository. No administrator access is required.
The server records the authenticated actor and time. Repeating the same
report for the same actor and profile is idempotent. The reference alone provides no proof of qualification. No report can release or revoke a model.
Do not treat a release as permission to use a model for a particular task.

## SeaweedFS for model bytes

Create a private bucket on the SeaweedFS S3 gateway and restrict the service
key to the tenant's model prefix. Grant read, write and multipart operations
including abort. Keep the bucket inaccessible to model clients. Configure
the native service with these non-secret values.

```sh
export ARSENAL_MODEL_STORAGE=seaweedfs
export ARSENAL_SEAWEEDFS_ENDPOINT=https://s3.example.org
export ARSENAL_SEAWEEDFS_BUCKET=arsenal-models
export ARSENAL_SEAWEEDFS_REGION=us-east-1
export ARSENAL_MODEL_PUBLIC_URL=https://arsenal.example.org
bws run -- ./target/release/arsenal-indentiadb
```

Inject `ARSENAL_SEAWEEDFS_ACCESS_KEY` and `ARSENAL_SEAWEEDFS_SECRET_KEY`
through BWS. The endpoint is the S3 origin without a bucket, credentials or
path. Use HTTPS except for loopback tests. Requests use path-style addressing.
Object keys are `tenants/<tenant>/models/sha256/<first-two-hex>/<sha256>`.
Arsenal verifies bytes before storage, checks them again during inspection
and verifies the full object before serving a GET, including range requests.
Files of 8 MiB or more use multipart writes with 64 MiB parts. Configure
cleanup of abandoned multipart uploads in the object store.

The default `filesystem` mode preserves existing installations. SeaweedFS
mode has no filesystem fallback. Keep `ARSENAL_BLOB_ROOT` private and writable
for temporary files and ordinary registry artifacts. Size it for concurrent
transfers and at least one full copy of the largest shard per active read.
Changing the setting does not copy existing data. For an existing catalog,
pause writes, back up metadata and bytes, copy each referenced digest to its
tenant key, verify the SHA-256 values and test pinned downloads before
retiring the previous store. Keep the old data for rollback.

## Upload from a Hugging Face client

Set `ARSENAL_MODEL_PUBLIC_URL` to the canonical Arsenal origin, without
`/huggingface`. The server uses it to issue upload URLs, independent of the
request Host. Allow streaming PUTs sized for the largest shard through the
reverse proxy. Redact `/huggingface/*/arsenal-lfs/*` in access logs. Inject a
dedicated Arsenal account with repository read and write as `HF_TOKEN` via
BWS. Set `HF_ENDPOINT` as in the download example. Use the basic LFS client
with `HF_HUB_DISABLE_XET=1`.

Save the following as `upload.py` and run `bws run -- python upload.py`.

```python
from dotenv import load_dotenv
load_dotenv()
from huggingface_hub import HfApi

api = HfApi()
api.create_repo("team/model", private=True, exist_ok=True)
result = api.upload_folder(repo_id="team/model", folder_path="./weights")
print(result.oid)
```

The supported model workflow includes private repo creation, preupload,
regular files, basic LFS batch and PUT, and NDJSON commits to `main`.
`upload_file` and `create_commit` can update a released model. Each commit
starts from the latest released main snapshot. Submit related files together.
Unreleased drafts do not accumulate. File deletion and `parentCommit` checks
are supported. The card validation endpoint warns that YAML is stored as data.
Inline content is limited to 1 MiB per file and the commit request to 32 MiB.
LFS actions expire after six hours and are consumed on success. A digest
alone cannot authorize another model or account to reuse an upload.
An administrator reviews each result through the same release workflow.

## Scheduling and bidirectional Git replication

Run [the worker](../registry/model-sync.mjs) with Node.js 22+, Git and Git LFS.
Use the same tenant and IndentiaDB endpoint as the API. Grant the worker
read/write access to the tenant's `modelSchedules` graph. Set
`ARSENAL_MODEL_API` to the public Arsenal origin. Supply
`ARSENAL_MODEL_CREDENTIAL` as a dedicated administrator's `login:key` and
the database credential through BWS. These credentials belong only in the
operator environment. For private HTTPS Git remotes use
`ARSENAL_MODEL_GIT_TOKEN_<NAME>` and optionally `ARSENAL_MODEL_GIT_USER_<NAME>`
(default `oauth2`). Never include credentials in a remote URL.

The following example sets two entries in `ARSENAL_MODEL_SCHEDULES`.

```json
[
  {"name":"MATRIX_PULL","repository":"models","model":"team/encoder",
   "source":"MATRIX","revision":"main","intervalSeconds":3600},
  {"name":"WEIGHTS","repository":"models","model":"team/generator",
   "git":"https://git.example.org/team/generator.git","branch":"main",
   "direction":"both","intervalSeconds":900}
]
```

```sh
bws run -- node registry/model-sync.mjs watch
# Alternatively, run a single pass over due schedules from a timer
bws run -- node registry/model-sync.mjs once
```

- The first run is due immediately. Subsequent runs are due the configured
  number of seconds after completion. Conditional IndentiaDB writes prevent
  duplicate claims. A crashed worker's lease expires after seven hours.
  Restart the process to reload configuration. Use a new schedule name when
  changing its target. The worker emits JSON summaries including job or
  revision IDs. A failed one-shot run exits nonzero.
- For HF pulls, the source alias must already be configured on the API.
  Git jobs support `pull`, `push` or `both` and a dedicated branch per model.
  The worker accepts HTTPS or an operator-controlled absolute local path.
  Keep a private temporary directory with space for the Git and LFS objects.
- In both directions the unit is a complete model snapshot. Incoming Git
  trees retain the original commit ID and wait for release. Start push-only
  jobs on an empty branch. Exports create a new commit on top of the last
  synchronized head using only released files and generated LFS tracking
  rules. Unrelated files on that branch would be removed. Never point a
  schedule at a shared source-code branch.
- If both sides changed, the remote branch disappeared or a reviewed import
  was rejected, the worker reports `diverged`. Inspect the two revisions and
  reconcile on a dedicated branch before resuming. No force pushes, history
  mirroring, automatic merges or remote deletion on revocation. Already
  exported copies are beyond Arsenal's release controls.
- Git imports accept regular non-executable files up to 1 MiB each (20 MiB
  total inline data) and canonical Git LFS pointers. Use simple paths for LFS
  weights. Symlinks, submodules and repository-controlled LFS configuration
  are unsupported. The worker does not check out remote files.

## Persistence and limits

- Grant the API access to the tenant graphs `modelSnapshots`, `modelSyncs`,
  `modelActions`, `modelUploads` and `modelProjects` plus account reads.
  Back up the graphs and corresponding content store together.
- The manifest binds origin, model, Git commit and sorted file paths, sizes,
  Git IDs, LFS data and SHA-256 checksums. Repeating the import verifies stored
  files and preserves release status. A conflicting manifest cannot replace
  an existing revision. Failed imports may leave unreferenced blobs.
- Three concurrent transfers per process, six hours per job, 4 MiB per
  metadata response, 4096 files, 512 GiB per snapshot. Only single-page
  complete trees are accepted. Job state survives restart. Interrupted
  transfers require a new sync. Cancel requests take effect at progress
  checkpoints. The catalog query is bounded at 1000 snapshots and by the
  native database response limit. Each snapshot accepts up to 128 reports.
- The data-only filter rejects unsupported extensions including Python and
  pickle-bearing weights, even when safetensors alternatives are present.
  Check the allowlist in [scan.rs](../backend/indentiadb/src/models/scan.rs).
  Header checks cover supported safetensors element widths, offsets, shard
  references and basic GGUF magic/version. They cannot establish that a
  model is safe. Do not enable remote code execution. Tensor element counts
  may differ from trainable parameter counts.
- Interoperability covers MatrixHub HF reads and Arsenal HF model discovery,
  refs, revision metadata, trees and GET/HEAD with single byte ranges.
  Use namespaced IDs. The worker handles Git transport. The native API
  does not serve Git smart HTTP, datasets, Xet or the MatrixHub admin API.

## Reproduce the integration check

Build the native HTTP server and set `ARSENAL_NATIVE_BIN` to its absolute
path. Set `ARSENAL_TEST_DB` to a disposable, anonymous loopback IndentiaDB
and `MATRIXHUB_CHECKOUT` to MatrixHub commit `05cc718`. Optionally set
`ARSENAL_TEST_HF_PYTHON` to a Python interpreter with python-dotenv and
huggingface_hub for a real snapshot_download check.

```sh
cargo build --locked -p arsenal-indentiadb
bws run -- sh registry/test-matrixhub.sh
```

The test overlays an extra upstream Go test without editing the checkout.
It uses the actual MatrixHub HTTP handlers and Git/LFS files, synthetic
accounts, a second fixture for refusals and transfer faults, and a real
native API restart. MatrixHub's full login, database and deployment are
outside this test.

Run the registry tests with the same disposable database and native binary.
Set `ARSENAL_TEST_WEED` to an absolute path to the SeaweedFS `weed` executable
for the storage check and the MatrixHub bridge. Set `ARSENAL_TEST_AWS` to an
AWS CLI binary to verify rejection of same-size corruption in the disposable
bucket. The test starts its own loopback `weed mini` instance
with temporary credentials. Use free default SeaweedFS ports. To exercise
real weights, set `ARSENAL_TEST_HF_PYTHON` and `ARSENAL_TEST_MODEL_DIR` to a
local flat model snapshot containing the data-only files. Allow space for the
bucket and a full staging copy of the largest file.

```sh
bws run -- node --test registry/model-sync.test.mjs
bws run -- node --test registry/model-uploads.test.mjs
```

The Git check uses a local bare remote, real LFS objects, concurrent claims,
a timed worker and a conflict. The storage check submits the model through
the HF SDK, releases it, restarts Arsenal and streams every file back for
independent length and SHA-256 comparison. It does not execute inference.
