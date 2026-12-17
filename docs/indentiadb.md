# Operating Arsenal with IndentiaDB

## Standalone registry

The API, CLI and worker require Node.js 22+ and one IndentiaDB tenant. Only
the SPARQL endpoint is needed. The operator runs the CLI inside the same
trust boundary as the database. A report worker needs access to snapshots
and jobs. Inventory workers also need read access to registry objects and
permission to publish snapshots. The API needs to read accounts and snapshots
and manage live objects and jobs. Reserve account writes for operators.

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

Run `sh registry/package.sh > arsenal-indentiadb.tar.gz` at the source root.
Extract into an empty directory on the target machine. Run the operator
commands from that directory. The archive includes the runtime modules,
report queries, example, notices and this guide. The two read-only SQL
export scripts stay in the source checkout for the migration operator.

### Start the API and worker

Set `ARSENAL_TENANT`, `INDENTIADB_URL` and a private absolute
`ARSENAL_BLOB_ROOT`. Set `ARSENAL_CATALOG` to a verified import revision if
the installation has an existing catalog. Leave it unset for a new registry.
Keep the same catalog revision across API processes and operator commands.

```sh
# One-time provisioning with a dedicated administrator key
bws run -- node registry/cli.mjs account admin operator
# Run these in separate terminals without the provisioning key
bws run -- node registry/cli.mjs serve
bws run -- node registry/cli.mjs worker
```

The API binds only to loopback. `ARSENAL_PORT` defaults to 8080. Terminate
TLS and apply request limits at a trusted reverse proxy before exposing it
to clients. API calls require `Authorization: Bearer <login>:<key>`. The API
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

Imported users start **disabled and non-administrative**. The exporter
flattens unconditional user, group and project rules to existing repository
keys. It uses repository-specific roles only where no matching rule exists.
It omits global roles, administrator privileges and any repository with a
conditional rule for the principal. Group membership changes after export
require separate permission updates. Review each account against its original
restrictions, replace its grants if necessary and use `account rotate` to
activate it with a new key. Reimport skips previously staged identities and
refuses conflicting logins. A legacy SSO, MFA or password session cannot
authenticate against this API.

### Generic files

| Method and path | Behavior |
| --- | --- |
| `PUT /artifactory/{repository}/{path}` | Requires write permission, Content-Length and X-Checksum-Sha256. Maximum 1 GiB. A verified upload starts as unscanned. Existing paths return 409. |
| `GET` or `HEAD /artifactory/{repository}/{path}` | Requires read permission. Only clean or released files are visible. Downloads verify the digest before sending bytes. |
| `GET /api/v1/search/quick?repository=libs&q=demo` | Searches released paths and exact SHA-256 values within the authorized repository. Narrow searches with more than 100 matches. |
| `DELETE /artifactory/{repository}/{path}` | Requires delete permission and the current X-Checksum-Sha256. A tombstone prevents the original import from reappearing. |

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

Existing scan, replication, migration and backup jobs use their original
handlers and queues. Drain them on the source before retiring it. The
importer never copies or executes arbitrary pending jobs.

## Database connections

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
bws run -- psql -X -qAt -v ON_ERROR_STOP=1 -f registry/export.sql > catalog.jsonl
export ARSENAL_BLOB_ROOT=/private/arsenal/blobs
catalog=$(bws run -- node registry/cli.mjs migrate catalog.jsonl /mnt/arsenal/storage | jq -er .revision)
bws run -- node registry/cli.mjs find "$catalog" libs demo
bws run -- node registry/cli.mjs get "$catalog" libs example/demo.bin ./demo.bin
```

Configure the source via libpq environment variables. Only the export needs
a source connection. The manifest contains private artifact metadata. Keep it
outside version control. The importer verifies each file's size and SHA-256,
deduplicates by digest within a tenant, and compares each batch to the records
read from IndentiaDB. Missing objects, duplicate coordinates, invalid paths
and incomplete input prevent catalog publication. Retries reuse verified
objects. The CLI searches by repository plus path substring or exact SHA-256.
Retrieval allows only `clean` or `released` entries and refuses to replace an
existing file. The catalog is a point-in-time operator view and cannot enforce
subsequent permission changes, holds or revocations. Do not expose it directly
to users.

The catalog import covers live filesystem artifacts. Use the separate account
export above to migrate identities and grants. S3 content, policy history,
queues, replication state and protocol metadata are outside this import.
The Rust distribution still runs SQL migrations on startup. These commands
leave the source database intact.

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
