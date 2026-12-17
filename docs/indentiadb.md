# Operating Arsenal with IndentiaDB

## Standalone registry

The Rust HTTP server uses IndentiaDB directly. The CLI and worker require
Node.js 22+. Use the same tenant and catalog revision for all three.
The API needs read access to accounts and published snapshots and read/write
access to sessions, jobs and live objects. Reserve account writes for the
operator. Workers need queue access, read access to the objects they process
and write access to snapshots for inventory publication.

Use the tenant slug from the service token. Graphs live under
`https://id.indentia.ai/sources/{tenant}/arsenal/`. Enforce tenant scope in
IndentiaDB and restrict access to this installation within the tenant.

Use a separate BWS environment per identity. Provide `INDENTIADB_TOKEN` to
the runtime. Inject a distinct `ARSENAL_ACCOUNT_KEY` only when provisioning
or rotating that account. Generate a random value of at least 32 bytes and
encode it as unpadded base64url. A human password is unsuitable. The account
record contains a SHA-256 verifier bound to the tenant and login. Keys are
never passed as command arguments. No credentials are needed in source files.

### Package the runtime

Build the SQL-free HTTP server with `cargo build --locked --release -p arsenal-indentiadb`.
Package it for the current platform with
`sh registry/package-native.sh > arsenal-indentiadb.tar.gz`. Set
`ARSENAL_NATIVE_BIN` for a non-default build path. Extract into an empty
directory and verify the checksum before running. The migration SQL and
source download verification script remain in the checkout. The smaller
`sh registry/package.sh` bundle includes a bearer-only Node.js API
(`node registry/cli.mjs serve`) for installations without a Rust executable.

The combined Rust binary selects this standalone API with
`ARSENAL_RUNTIME=indentiadb`. By default it runs the
[full registry](registry-store.md), which also stores its state in
IndentiaDB. The two services use different account and catalog graphs.
Use the import procedure for the service that will receive traffic.

### Start the API and worker

Set `ARSENAL_TENANT`, `INDENTIADB_URL` and a private absolute
`ARSENAL_BLOB_ROOT`. Set `ARSENAL_CATALOG` to a verified import revision if
the installation has an existing catalog. Leave it unset for a new registry.
Keep the same catalog revision across API processes and operator commands.

```sh
# One-time provisioning with a dedicated administrator key
bws run -- node registry/cli.mjs account admin operator
# Run these in separate terminals without the provisioning key
bws run -- ./bin/arsenal-indentiadb
bws run -- node registry/cli.mjs worker
```

The API binds only to loopback. `ARSENAL_PORT` defaults to 8080. Terminate
TLS and apply request limits at a trusted reverse proxy before exposing it
to clients. Service clients send `Authorization: Bearer <login>:<key>`. The API
reads the account on every request. It returns 401 for a disabled account
or invalid key, 403 for a missing permission and 503 on database failure.
`GET /api/v1/me` shows the caller's effective grants.

### Accounts and authorization

Create a separate service account with a different key. Use a private JSON
file containing the entire desired set of repository permissions, for example
`[{"repository":"libs","actions":["read","write"]}]`. Only `read`, `write` and
`delete` are supported. Omitted grants are revoked. An empty array removes
all repository grants. Administrator access is instance-wide.

```sh
bws run -- node registry/cli.mjs account create publisher
bws run -- node registry/cli.mjs account permissions publisher /private/grants.json
bws run -- node registry/cli.mjs account show publisher
# Inject the replacement key only for rotation
bws run -- node registry/cli.mjs account rotate publisher
bws run -- node registry/cli.mjs account disable publisher
```

For migration, export during the same write freeze as the filesystem
catalog. Use libpq environment variables for the source connection. Keep the
export private. It contains logins, IDs, former status flags and grants.
It excludes credentials, authenticators, password hashes and sessions.

```sh
umask 077
bws run -- psql -X -qAt -v ON_ERROR_STOP=1 -f registry/export-accounts.sql > /private/accounts.jsonl
bws run -- node registry/cli.mjs stage-accounts /private/accounts.jsonl
bws run -- node registry/cli.mjs account show publisher
```

Imported identities start **disabled and non-administrative**. No previous
password, session, SSO or MFA enrollment authenticates against this service.
Review each account before issuing a new BWS key with `account rotate`.
For a previously active source administrator, an operator may explicitly
run `bws run -- node registry/cli.mjs account restore-admin NAME` with a
fresh key while the account is still inactive. This action rejects ordinary
users. Reimport skips staged identities and refuses conflicting logins.

The export records unconditional direct, project and group grants for
existing repository keys. It uses repository roles only where no matching
rule exists. A conditional rule suppresses that principal's repository pair.
Global roles and conditional grants need manual review. View the original
group UUIDs in `account show NAME`. Run
`bws run -- node registry/cli.mjs account revoke-group NAME GROUP_UUID`
to remove the specified group's contributions for that account. Independent
grants remain in effect. Replacing the complete permission list removes its
old group associations. Membership changes in the source do not synchronize.

### Browser sessions

Use the Rust API behind same-origin HTTPS and preserve the original Host
header. POST the account name and a freshly issued account key as
`username` and `password` to `/api/v1/auth/login`. The browser receives a
Secure, HttpOnly, SameSite=Strict cookie. IndentiaDB stores the session
digest and account version. The JSON token fields stay empty. A session
lasts 15 minutes. POST to `/api/v1/auth/refresh` to rotate the cookie, up
to eight hours from login. POST to `/api/v1/auth/logout` to invalidate it.
Rotation, disablement and permission edits invalidate prior cookies.
Use the bearer API for service integrations. Choose the [full registry](registry-store.md)
to retain the original SSO, MFA and password flows. Keep all required
controls in place when selecting accounts for migration.

### Generic files

| Method and path | Behavior |
| --- | --- |
| `PUT /artifactory/{repository}/{path}` | Requires write permission, Content-Length and X-Checksum-Sha256. Maximum 1 GiB. A verified upload starts as unscanned. Existing paths return 409. |
| `GET` or `HEAD /artifactory/{repository}/{path}` | Requires read permission. Visible files are clean, released or verified as previously unheld. Downloads verify the digest before sending bytes. |
| `GET /api/v1/search/quick?repository=libs&q=demo` | Searches visible paths and exact SHA-256 values within the authorized repository. Narrow searches with more than 100 matches. |
| `GET /api/v1/search/quick?q=demo&limit=10` | Returns `results` across readable repositories. The default limit is 10, maximum 50. Single alphanumeric terms of 4–32 characters tolerate one edit. |
| `GET /artifactory/api/search/artifact?name=*demo*&repos=libs` | File name glob with * and ?. Omit repos for all readable repositories. Send `X-Result-Detail: info` for paths, sizes and dates. |
| `DELETE /artifactory/{repository}/{path}` | Requires delete permission and the current X-Checksum-Sha256. A tombstone prevents the original import from reappearing. |

Administrators can inspect rejected file names through global quick search
and web search. Downloads and scoped registry searches keep them hidden.
The API returns 422 when an initial query exceeds 4,096 candidates.
Use `GET /readyz` to verify access to the catalog marker or provisioned accounts.
A failed database check returns 503. The liveness route is `GET /health`.

After an independent scan and policy review, an operator can release or reject
the exact digest. This command records a decision. It does not run a scanner.

```sh
bws run -- node registry/cli.mjs decision released libs example/demo.bin "$digest"
bws run -- node registry/cli.mjs decision rejected libs example/demo.bin "$digest"
```

Uploads and downloads need temporary space for one copy per concurrent
transfer. Deletion retains deduplicated bytes. Back up the tenant graphs and
blob directory together. Preserve tombstones when restoring a catalog.

### Supply chain jobs

Publish a snapshot with `bws run -- node registry/cli.mjs publish registry/example.json`
in a disposable tenant. Replace the example with your own inventory for
operational use. Administrators can request a synchronous report at
`GET /api/v1/supply-chain/{revision}/{kind}` or submit the following JSON to
`POST /api/v1/jobs`. Replace the placeholder with the returned revision.

```json
{"revision":"<64 lowercase hex characters>","kind":"applications","issue":"CVE-2021-44228"}
```

Use `applications`, `licenses`, `rejected`, `rebuilds` or `suppliers`. Only
applications, rebuilds and suppliers accept an optional issue. Poll
`GET /api/v1/jobs/{id}` for the state and result. The background worker
claims a versioned IndentiaDB record with a two-minute lease and conditionally
publishes the result. A new worker can recover an expired lease. Jobs have
at most three attempts and a 256 KiB result limit. Use a synchronous report
for larger responses. Keep worker clocks synchronized. Running
`bws run -- node registry/cli.mjs work` processes at most one job.

The queue also supports two file operations. Both require an exact digest
and access to the same storage and catalog as the API. A job never accepts
a filesystem path outside the registry or a network location.

```json
{"kind":"publish","repository":"inventory","path":"shop.json","sha256":"<64 lowercase hex characters>"}
```

- `publish` reads a released inventory of up to 16 MiB, checks its size,
  digest and release status, then publishes the immutable graph. Use the
  returned revision in report jobs. This operation is idempotent.
- `integrity` checks the current artifact against its size and digest.
  Inspect `result.verified` even for a completed job. A successful integrity
  check cannot release an unscanned file.

### Migrate the scan queue

Freeze writes, stop the source schedulers and wait for active scans to
finish before exporting. A running lease aborts the export. Capture the
queue and accounts in the same freeze as the catalog. Keep these files
private. Use the source checkout for the read-only export commands.

```sh
umask 077
bws run -- psql -X -qAt -v ON_ERROR_STOP=1 -f registry/export-jobs.sql > /private/scans.jsonl
# After importing the catalog, set ARSENAL_CATALOG to its verified revision
bws run -- node registry/cli.mjs stage-scans /private/scans.jsonl
```

Each record keeps its UUID, priority, attempts, retry limit and earliest run
time. Repeating the same import leaves the existing state intact. A different
catalog or a changed record under the same ID causes a conflict. An instance
administrator can inspect the job at `GET /api/v1/jobs/{id}`.

- A pending `hosted_upload` or `proxy_file` with an exact digest in the
  imported repository can run as an offline vulnerability scan. The worker
  checks the file size and digest before invoking Trivy. Set absolute paths
  in `ARSENAL_TRIVY_BIN` and `ARSENAL_TRIVY_CACHE` and supply a populated
  offline database before starting that worker. Check its freshness separately.
  The scan records findings and never changes the release status.
- Unresolved digests, unsupported kinds, incomplete scan coverage, prepared
  scans, identity constraints and requeue requests require review. The
  importer preserves unsupported entries as `review` and never runs a source
  command. A scan that identifies no packages also enters `review`. Failed
  source jobs remain failed. Inspect all such entries before cutover.
- Replication, backup and migration queues still require their source
  handlers. Keep the source available until they have drained.

### Retain job status history

The separate history export covers 13 source queues, including backups,
restore, sync, distribution, MCP, Nexus and migration tasks. Use it during
the same freeze to preserve the source table, ID, state and creation time.
Scheduling, commands, destinations and results remain with the source.
This export contains no executable tasks. A completed, failed or cancelled
job becomes an `archived` reference. Other states are marked `review`.
An administrator can inspect each reference at `GET /api/v1/jobs/{id}`.
For a non-UUID source ID the CLI returns a stable replacement UUID in
`remapped`. Keep that mapping alongside the private export.

```sh
umask 077
bws run -- psql -X -qAt -v ON_ERROR_STOP=1 -f registry/export-job-history.sql > /private/history.jsonl
bws run -- node registry/cli.mjs stage-history /private/history.jsonl
```

## Legacy distribution database connections

Use a dedicated tenant, index prefix and service accounts per installation.
Deny other principals access to both the named graphs and the search indices.
The tenant slug scopes identifiers. Storage authorization must enforce the
same boundary. Keep the two listeners internal and use TLS.

| Variable | Purpose |
| --- | --- |
| `ARSENAL_TENANT` | IndentiaDB tenant slug starting with a lowercase ASCII letter or digit, followed by up to 62 lowercase letters, digits or hyphens |
| `INDENTIADB_URL` | HTTPS origin serving `/sparql` and `/update`, typically port 7001 |
| `INDENTIADB_TOKEN` | Tenant-scoped bearer credential. The Rust report reader also supports `INDENTIADB_TOKEN_FILE`. |
| `INDENTIADB_SEARCH_URL` | HTTPS origin of IndentiaDB's Elasticsearch-compatible API, typically port 9200 |
| `INDENTIADB_SEARCH_USERNAME`, `INDENTIADB_SEARCH_PASSWORD` | Basic credentials for the indexing account. The Rust service accepts `INDENTIADB_SEARCH_PASSWORD_FILE` too. |
| `INDENTIADB_SEARCH_INDEX_PREFIX` | Unique lowercase prefix, for example `arsenal-lab-`. Use a fresh prefix on migration. |
| `READYZ_REQUIRE_SEARCH` | Set to `true` to fail readiness when the search listener is unavailable. |
| `ARSENAL_BLOB_ROOT` | Private directory for the imported catalog's content-addressed binaries |

Inject credentials at runtime. The CLI accepts unauthenticated HTTP only on
literal loopback addresses for disposable development instances. The Rust server
report reader requires HTTPS and a token. The standard Compose stack uses
operator-managed IndentiaDB endpoints. After setting the search connection,
check index creation and the bootstrap reindex, then verify indexed documents
directly. A successful quick search alone can be a database fallback. Native
advanced search and the Artifactory-compatible web search still use SQL.

The search client writes `allowed_principals` for the indexing identity.
Provision the matching `user:<username>` principal. Each quick search filters
repository IDs and rechecks live visibility, deletion and quarantine data.
Use dedicated credentials, even when the indexed repository is public.

## Supply chain snapshots

See [example.json](../registry/example.json) for a complete input. Publish a
new capture after each change. Save the returned revision with the release
evidence. The CLI stages RDF triples in a content-addressed named graph, reads
them back, verifies the digest and then records a publication marker. A retry
of the same inventory produces the same revision. An interrupted write does
not publish a partial report. Existing revisions remain available.

- Use UTC `capturedAt`, one record per immutable SHA-256 image digest and
  explicit `approved`, `rejected` or `unknown` status. Supply base image digests
  from build provenance. Every base must have an inventory entry.
- Supply current workloads with a stable per-container ID, application,
  environment, running flag and digest. Only `production` and `running: true`
  count for production impact. Rejection means the image is rejected at
  capture time. The report does not infer a rejection timestamp.
- Alternatively replace `workloads` with `clusters`, an array containing
  `name`, `environment` and `pods` (a complete Kubernetes PodList) per cluster.
  Only containers reporting a running state are included. Their observed
  `imageID` must resolve to an inventory digest. Label precedence is
  `app.kubernetes.io/part-of`, `app.kubernetes.io/name`, then `app`.
  Only the identity and status fields are indexed. Keep raw PodLists private.
- List builds with an immutable build ID and output digest. The rebuild report
  follows one or more base-image edges and matches both image findings and
  findings on a base's dependencies. A result identifies an affected ancestor.
- Provide `direct` roots and `components` for each image, or replace both
  with `bom` containing a CycloneDX JSON document. The importer accepts the
  Arsenal export with VEX, checks any root SHA-256 against the image digest,
  and requires versioned package URLs and explicit dependency links.
  Supply only findings applicable to the installed version. Resolved,
  false-positive and unaffected VEX entries are excluded. Flat SBOMs cannot
  establish indirect dependencies. Missing supplier names are grouped as
  `Unknown`. An empty findings list is not proof of a clean scan.
- `forbiddenLicenses` uses exact, case-sensitive identifiers or expressions.
  It is an input policy, with no SPDX expression evaluation. A transitive
  component is reachable through at least one other package and is not a
  direct dependency of that image. Supplier ranking counts distinct
  (image digest, versioned package URL, issue) tuples per supplier.
- The reports use an explicit capture. Runtime inventory, scan results,
  provenance and policy must be supplied by the publisher. There is no
  automatic synchronization from live clusters.

## Move a filesystem catalog

This is an operator-only, offline import. The source must have a consistent
filesystem snapshot using Arsenal's standard repository directories. Stop
writes while capturing the SQL metadata and bytes. Use an isolated destination
and a private export directory. The source is read-only. Keep it and its
backups until all workflows have been verified.

```sh
umask 077
bws run -- psql -X -qAt -v ON_ERROR_STOP=1 -f registry/export.sql > source.jsonl
# Optional while the original API is still online
bws run -- node registry/verify-downloads.mjs source.jsonl > catalog.jsonl
export ARSENAL_BLOB_ROOT=/private/arsenal/blobs
catalog=$(bws run -- node registry/cli.mjs migrate catalog.jsonl /mnt/arsenal/storage | jq -er .revision)
bws run -- node registry/cli.mjs find "$catalog" libs demo
bws run -- node registry/cli.mjs get "$catalog" libs example/demo.bin ./demo.bin
```

The optional verification step uses `ARSENAL_SOURCE_URL` and a BWS-supplied
`ARSENAL_SOURCE_TOKEN` with the intended audience's read scope. It reads
only generic local uploads whose quarantine state, hold time and hold source
were all null. Only HTTP 200 with matching size and SHA-256 preserves the
state as `not_quarantined`. This is evidence of prior visibility, never a
clean scan. Denials remain hidden and mismatched bytes stop verification.
Use the unverified source file directly to keep all unknown entries hidden.
Protect both exports from modification.

Configure the source via libpq environment variables. Only the export needs
a source connection. The manifest contains private artifact metadata. Keep it
outside version control. The importer verifies each file's size and SHA-256,
deduplicates by digest within a tenant, and compares each batch to the records
read from IndentiaDB. Missing objects, duplicate coordinates, invalid paths
and incomplete input prevent catalog publication. Retries reuse verified
objects. The CLI searches by repository plus path substring or exact SHA-256.
CLI reads honor the latest decisions and tombstones. Retrieval refuses to
overwrite files. The operator has tenant-wide privileges. Keep the CLI and
private storage outside the user-facing trust boundary.

The catalog import covers live filesystem artifacts. Use the separate
account and scan imports above for grants and jobs. S3 content, policy
history, other queues, replication state and package-specific metadata
remain with the source. Keep a snapshot and prevent concurrent writers.
If validation fails, keep writes frozen and route clients back to the
source. Reconcile any destination writes before switching back.

## Verification

Run the offline checks with `node --test registry/*.test.mjs`. Set
`ARSENAL_TEST_DB=http://127.0.0.1:7001` for the integration checks against a
disposable IndentiaDB. These tests write synthetic data to random tenant
graphs. Discard the test instance afterwards.

For a separate authentication check, set `ARSENAL_TEST_AUTH_DB` to a
disposable loopback instance with authentication and tenant scoping enabled.
Disable anonymous access. Configure
`ARSENAL_TENANT` and `ARSENAL_TEST_OTHER_TENANT` as distinct test tenants.
Use BWS to inject `ARSENAL_TEST_WRITER` and `ARSENAL_TEST_READER` for the
first tenant and `ARSENAL_TEST_OTHER` as a writer for the second. Run
`bws run -- node --test registry/graph.test.mjs`. The test publishes an
example in each tenant and checks anonymous, read-only and cross-tenant
access, including a check for residual triples after denied writes.

For the cross-runtime integration test, set `ARSENAL_NATIVE_BIN` to the
absolute path of the compiled Rust binary and set `ARSENAL_TEST_DB` as
above. To include real offline scans, also set `ARSENAL_TRIVY_BIN` and
`ARSENAL_TRIVY_CACHE` to the executable and a preloaded cache. The test
suite uses synthetic identities and artifacts in disposable tenant graphs.

```sh
cargo test --locked -p arsenal-indentiadb
bws run -- node --test registry/*.test.mjs
```
