# Arsenal Hub (Hangar-compatible features on IndentiaDB)

The `arsenal-indentiadb` HTTP service now includes a Hub layer that re-implements
the Hangar model/dataset hub feature set without copying Hangar code. All
metadata lives in IndentiaDB; blobs, LFS objects, Xet xorbs and dataset files
live in the configured model blob store (filesystem or SeaweedFS/S3).

## Feature areas

### First-class datasets and Dataset Viewer
- Create with `POST /api/repos/create` (`type=dataset`) or `POST /api/hub/repos`.
- Hugging Face dataset API at `/api/datasets/{ns}/{name}` (info, revision, refs,
  tree, preupload, commit, parquet, croissant, resolve).
- Dataset Viewer API at `/datasets-server/...`: `info`, `is-valid`, `splits`,
  `first-rows`, `rows`, `search`, `filter`, `statistics`, `size`, `parquet`.
- Viewer parses CSV, TSV, JSONL/NDJSON, JSON arrays and plain text. Parquet
  inspection/export endpoints are present as safe stubs returning empty lists.
- Commits create immutable snapshots in `hubDatasets`; refs are in
  `hubDatasetRefs`. Snapshot metadata records splits and row counts.

### Git smart HTTP and git-lfs
- `/{ns}/{name}.git/...` (models) and `/datasets/{ns}/{name}.git/...` (datasets)
  speak Git smart HTTP using the system `git` binary over per-repository bare
  clones stored under the blob root (`{root}/{tenant}/git/...`).
- Authentication is HTTP Basic (any username, API key as password) or the
  service Bearer format `login:key`; public read repos allow anonymous clone.
- Git LFS: `info/lfs/objects/batch`, signed upload/download URLs, single-part
  PUT with SHA-256 verification, and `verify`. Locks return 404 with
  `{"message": "Locking is not supported"}`.
- Hub API commits are materialised into the bare repository (so `git clone`
  sees them), and a successful `git push` to `main` is imported back into Hub
  snapshots (so the Hub API, Dataset Viewer, Ollama and Discover see it).
- `git` must be installed on the runtime host/container. Git LFS object
  ownership is enforced at commit time: an author must have uploaded the bytes
  or be able to read a repository that already holds the object.

### Xet uploads
- `GET /api/{models|datasets}/{ns}/{name}/xet-write-token/{rev}` returns
  `{accessToken, exp, casUrl}` plus the `X-Xet-*` headers; read tokens return 404.
- CAS endpoints under `/xet-cas`: chunk dedup query (always 404), xorb upload
  with full chunk decompression (None/LZ4-frame/BG4) and BLAKE3 keyed merkle
  verification, and shard upload (v1 and streamed NDJSON v2) with validation
  and reassembly into whole SHA-256 addressed LFS objects. Xorbs are retained
  as an upload cache; Xet download metadata is never emitted.

### Ollama registry and LM Studio
- `/v2/{ns}/{name}/manifests/{tag}` builds an Ollama manifest on the fly from
  GGUF files. Tags match quant groups case-insensitively or full GGUF filenames;
  `latest` prefers `Q4_K_M`, then the documented fallback order.
- Layers include the model (LFS digest), projector (`mmproj-*.gguf`), template
  (repository `template` or generated from `tokenizer.chat_template`), system,
  params and license; config blobs are generated deterministically and stored
  in `hubOllamaBlobs`.
- `/v2/{ns}/{name}/blobs/{digest}` supports HEAD, GET and byte ranges.
- Private/internal/gated repos use Ollama's registry token flow
  (`/v2/token`) with Ed25519 public keys registered through
  `/api/v1/me/ollama-keys` and nonce replay protection.
- The UI provides Ollama pull commands and key management, plus LM Studio
  folder-layout download instructions (`HF_ENDPOINT` + `hf download`).


### Importing from S3 (Ceph RGW) and Hugging Face
- UI page `/import` has two tabs:
  - **S3 / Ceph RGW**: paste an `s3://bucket/prefix` URL (for example the
    `deepseek-v41-flash-uncensored-archives` archive path), set the endpoint
    (`http://10.10.0.7:7480` for the htz-fsn1-06 HDD tier), optional
    access/secret keys (blank uses the server's `AWS_ACCESS_KEY_ID` /
    `AWS_SECRET_ACCESS_KEY`), inspect the bucket, then import into a model or
    dataset repository. A 40-hex revision segment is detected automatically.
  - **Hugging Face Viewer**: paste a URL such as
    `https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214`, inspect
    upstream metadata/files, and download directly into Arsenal. Optional HF
    token supports private/gated repositories (`HF_TOKEN` env fallback).
- Both importers stream files into the blob store (filesystem or SeaweedFS),
  verify sizes and hashes (SHA-256 for LFS objects, git blob oid for regular
  files), store large/weight files as LFS pointers, create a released snapshot
  and materialise the corresponding Git commit. Progress and state live in
  IndentiaDB (`hubImports`) and are visible under `/import` and the API.
- API:
  - `POST /api/hub/imports/s3/preview`, `POST /api/hub/imports/s3`
  - `POST /api/hub/imports/hf/preview`, `POST /api/hub/imports/hf`
  - `GET /api/hub/imports`, `GET /api/hub/imports/{id}`,
    `POST /api/hub/imports/{id}/cancel`
- CLI (talks to a running `arsenal-indentiadb` server; set `ARSENAL_URL` and
  `ARSENAL_TOKEN=login:key`):
```sh
arsenal-indentiadb import s3 \
  --s3-url s3://deepseek-v41-flash-uncensored-archives/OpenUncensored/DeepSeek-V4.1-Flash-1214-Uncensored/fd9ada7b1790658c30f1b930e5bcff3ca2d0a409/ \
  --endpoint http://10.10.0.7:7480 \
  --repo OpenUncensored/DeepSeek-V4.1-Flash-1214-Uncensored
arsenal-indentiadb import hf \
  --url https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214 \
  --repo acme/deepseek-v4.1-flash-1214
```
  Use `--json`, `--no-wait`, `--visibility`, `--type`, `--license`, `--task`,
  `--library`, `--tags` and `--description` as needed. Credentials are held in
  memory for the job only and are never written to IndentiaDB or logged.

### Community API
- Collections CRUD and items (`/api/collections...`).
- Likes and likers for models and datasets.
- Gated repositories with manual or automatic access requests, approvals and
  rejections; global admin listing at `/api/hub/access-requests`.
- Discussions and pull requests per repo: list/create/get/patch, comments,
  comment edit/hide, merge, status and title.

### Indexing, viewers and Discover
- Model index (`/api/hub/models/{ns}/{name}/index`), quants (`/quants`),
  safetensors/GGUF header viewer (`/header`), dependencies (`/dependencies`)
  and stats (`/stats`).
- Model/dataset repo API under `/api/hub/repos` with facets and metadata edits.
- Discover proxies upstream Hugging Face search/detail for models and datasets
  and marks `in_arsenal`, `partially_in_arsenal` and `arsenal_state`.
- Model/dataset read APIs are public/optional-auth; writes require Bearer/session
  auth and repository write permission. Gated repos enforce approved access.
- HF-compatible `PUT /api/{models|datasets}/{repo}/settings` and
  `POST /api/validate-yaml` are supported alongside the Hub UI API.

## Environment
- `ARSENAL_PUBLIC_URL` (or `ARSENAL_MODEL_PUBLIC_URL`) is used to build clone,
  commit, LFS and Xet URLs.
- `ARSENAL_HUB_UPSTREAM` (default `https://huggingface.co`) controls Discover.
- `ARSENAL_HUB_SECRET` (fallback `JWT_SECRET`) signs Hub/LFS/Xet/Ollama tokens.
- `git` is required for Git smart HTTP and snapshot <-> bare repository sync.

## Known differences from Hangar
- Parquet row viewing/statistics and Parquet export are not implemented; CSV,
  TSV, JSON, JSONL and text datasets are fully viewable.
- Dataset/config auto-detection is intentionally small (`default` config,
  filename-derived splits).
- The native UI API is mounted under `/api/hub/...` instead of
  `/api/hangar/v1/...`.
- Git pack storage uses a local bare clone per repository under the blob root
  rather than a packed object store (S3 pack storage is via the filesystem root
  in this deployment).
- Mirror/pull jobs, webhooks, quotas and admin audit endpoints from Hangar's
  broader native API are not part of this Hub layer.
