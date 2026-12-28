# Full registry storage and cutover

This guide applies to the default `arsenal` executable, including its protocol
handlers, SSO, replication and background workers. Use a build from this
revision. The [standalone service](indentiadb.md) uses separate graphs and
a different account model. Its CLI import does not populate this API.

## What persists

Set `INDENTIADB_URL` to an HTTPS origin serving `/sparql` and `/update`.
Plain HTTP is accepted only on an explicit loopback IP. Use a dedicated
`ARSENAL_TENANT` (lowercase letters, digits and hyphens, at most 63 characters,
no leading hyphen). Give the service a tenant-scoped read/write token through
your secret manager as `INDENTIADB_TOKEN`. Do not give end users direct graph access. Registry
history can include password hashes, encrypted secrets and deleted records.
Keep keys such as `JWT_SECRET`, SSO and migration encryption keys in a secret manager.
Retain existing keys during a move. Bootstrap a fresh installation with
`ADMIN_PASSWORD`.

IndentiaDB holds the authoritative registry state, including accounts, group
membership, repository and project privileges, tokens, tasks, scan results
and searchable artifact metadata. The named graph is
`https://id.indentia.ai/sources/{tenant}/arsenal/registry/v1`. Revisions carry
the changed rows, invalidations and a reference to the previous revision.
The client verifies the SHA-256 chain on read. A conditional SPARQL update
advances the head only when the expected previous head is still current.
A writer that loses the race cannot replace a newer revision.

Arsenal splits changes larger than 4 MiB into immutable UTF-8 blocks. It
reads each block back, verifies its digest and stages an ordered manifest
before advancing the head. This keeps individual reads under the 64 MiB
response limit. A transaction can contain up to 128 blocks. Split larger
operations into batches. An interrupted or competing writer can leave
unreferenced blocks, but readers cannot observe part of a transaction.

The registry uses IndentiaDB for every durable record. At transaction entry,
Arsenal reads the tenant head and verifies the revisions it has yet to apply.
The Rust store keeps a discardable projection of those rows in memory.
`sqlparser` parses the backend's parameterized statements. The store evaluates
them directly against the rows and checks keys, references and domain rules.
Savepoints share unchanged rows. A rollback discards tentative changes and
events. A commit publishes the changed rows and deletions to IndentiaDB
before returning success. There is no embedded database, local registry
file or secondary SQL endpoint.

Installations already on the v1 IndentiaDB registry graph keep their
existing tenant and revision history. The offline import below is for a
registry still using the previous relational service. Rehearse on a copy
before cutover. The projection must fit in each process's memory and joins
can scan multiple sets of rows. Test latency and memory use with a
representative catalog and concurrent workers.

A failed refresh cannot authorize a request from a stale projection. A
timeout during publication can leave the outcome unknown. Check the actual
record before retrying a non-idempotent operation.

On startup and catch-up, Arsenal walks revisions from newest to oldest and
verifies each block. Each change contains a complete row or a deletion.
Arsenal keeps the first change it sees for each row and checks the resulting
state before making it visible. Replay still needs to read the entire missing
chain. Allow time for this step before routing requests to a restarted server.

The server enables snapshot reads by default. An independent query may read
the committed state while a writer is busy, after checking the tenant head.
Setting `ARSENAL_STORE_SNAPSHOT_READS=false` serializes reads with the writer.
Snapshots share unchanged pages. A reused reader releases indexes for table
versions it no longer reads.

Quick search can run against the authorized projection without a separate
index; the bundled IndentiaDB Community Edition works this way. For
installations using the search API of IndentiaDB Enterprise, configure
`INDENTIADB_SEARCH_URL` and a dedicated prefix, then rebuild that index from
the migrated catalog. Supply chain reports use separately published inventory
revisions. Importing registry metadata does not infer a production deployment
or a dependency graph. See the [five report examples](../README.md#software-supply-chain-knowledge-graph).

The filesystem or object store still holds artifact bytes. Preserve all
storage paths, object keys and backend configuration. Back up these bytes and
the IndentiaDB tenant at the same write boundary.

## Overview page

Storage totals, recent publications and recent builds have separate indexes.
The first request for each index builds it on a snapshot outside the writer
lock. The metrics scheduler also requests storage totals. Before installing
an index, Arsenal reconciles pages changed during the build. Subsequent
commits and replays update the changed rows. A rollback leaves the indexes
unchanged. The storage summary reports the last calculation time in
`computedAt`. It counts
live files per repository and counts a shared SHA-256 digest once across the
instance for binary storage.

The overview reads the newest files and tags from readable repositories.
Path permissions and package grouping apply before the result limit.
`GET /artifactory/api/build?recent=5` returns the five most recently started
distinct build names the caller can read. Add `&project=KEY` to select a
project. Omitting `recent` keeps the standard build listing.

The package browser can restrict a catalog request with `repos=repo-a,repo-b`.
On first use, Arsenal groups file, property and tag rows by repository within
each page. Changes invalidate the groups on the affected pages. A scoped
catalog build processes only the requested readable repositories. The
response still applies the caller's path permissions.

To measure local index construction and reads with 100,000 and 1,000,000
synthetic files, run the following command on a machine with spare memory.

```sh
cargo test --locked -p arsenal-store --lib overview_index_scale -- --ignored --nocapture
```

The benchmark times a copy of the totals and a lookup of 15 files with
distinct names and timestamps in one repository. It excludes network
requests, permissions and package parsing. Test concurrent uploads, many
repositories, restrictive path rules and repeated publications of a single
package separately. These cases can require reading many more candidates.
Allow memory for the indexes and measure initial replay time on each replica.

## Download history and CI latency

The proxy worker combines up to four ready download records per transaction.
It never waits for a batch to fill. Under pool pressure it takes at most two,
and hosted download workers reduce their batch limit to 16. Each serve still
has its own history row. A cache fill resolves the catalog entry first and
attributes its checksum only to recent downloads of that entry.

Daily totals for hosted and proxy downloads and the last hosted pull per
artifact are computed from retained history. Each page caches its summary
until that page changes. The first calculation reads the detail rows outside
the writer lock. Deleting history also removes its contribution to summaries.

Leave `DOWNLOAD_STATS_RETENTION_DAYS` unset to keep history. Before setting
it, check the longest analytics, audit and cleanup window, including every
`no_downloads_days` policy. A shorter period can make a recently used
artifact look unused. Retention selects expired rows on a snapshot, checks
their age again during deletion and yields under pool pressure.

To investigate delays, compare these signals over the same time interval.

| Signal | What to check |
| --- | --- |
| `ak_registry_projection_rows{table="…"}` | Row counts by table, including soft-deleted rows. This gauge measures rows, not bytes. |
| `ak_proxy_download_batch_size` | Number of proxy records in each flush. |
| `ak_download_event_queue_depth` and `ak_download_events_dropped_total` | Whether workers keep up with downloads and whether events are lost. |
| `registry store contention` and `slow registry projection holder` | Compare wait time with lock duration and the last statement fingerprint. Debug logs include `held_us` for short holds. |
| Process memory, major page faults and Linux I/O pressure | A stalled working set can block even `/livez`. Check the memory budget of all services sharing the same container. |

`/readyz` checks the database and applied schema in a single uncached query
with a two-second deadline. It runs the other dependency probes concurrently.
If the database check times out, the server reports HTTP 503. These deadlines
depend on the runtime being able to schedule work.

When Arsenal and IndentiaDB share a host, measure both processes during
startup, concurrent pulls, replication and the idle period that follows.
Include scan workers, swap activity and any separate search service in the
host budget. The [backend allocator guide](operations/backend-memory-allocator.md)
describes cache limits and how to release unused memory between builds.

## Offline import

1. Rehearse on an isolated copy. The exporter expects the final source schema
   from the previous full distribution (316 registry tables). Upgrade older
   sources with that distribution first. Inventory any custom tables and
   extensions separately. Check that the source reader can see **every** row.
2. Freeze uploads, account changes, workers and replication on every source
   replica. Copy the artifact store without changing object keys. Keep an
   untouched recovery copy. Do not start the new backend before import.
3. Build the target and the one-time importer. On the source host only, use
   the existing read-only database client with source connection variables
   supplied from your secret manager. The generated query uses a consistent read-only snapshot.
   The destination binary never connects to the source.

```sh
cargo build --locked --release -p arsenal-backend --bin arsenal
cargo build --locked --release -p arsenal-store --bin arsenal-import
umask 077
set -eo pipefail
snapshot=$(mktemp "${TMPDIR:-/tmp}/arsenal.XXXXXXXX")
./target/release/arsenal-import --export-query |
  psql -X -qAt -v ON_ERROR_STOP=1 > "$snapshot"
```

4. Treat the export as sensitive. Use encrypted storage and transfer and
   restrict access to the migration operator. Set the destination origin
   and tenant explicitly. The destination must be a **new, empty** registry.

```sh
export ARSENAL_TENANT=arsenal-rehearsal
export INDENTIADB_URL=https://indentiadb.example.org
./target/release/arsenal-import --new-tenant "$ARSENAL_TENANT" < "$snapshot"
./target/release/arsenal
```

5. Compare the reported count with the export. The importer validates column
   types, declared counts, constraints, references and the end marker. It
   rereads the destination with a fresh projection. An interrupted transfer
   can leave unreferenced staged revisions. Do not discard the source.
6. Verify existing login and SSO, group and repository grants, a denied
   download, search visibility, checksum equality and queue recovery.
   Restart both services and repeat. Revoke a grant and retest with an
   existing session. Require `/readyz` to fail when the engine is unavailable.
   Include the actual package formats, replica count and data volume of this
   installation before directing clients to the target.
7. For rollback before new writes, stop the target and return traffic to
   the frozen source and its matching byte store. After new writes, freeze
   the target and reconcile them first. There is no reverse replication.
   Retire the source and securely dispose of exports only after acceptance.

## Local validation

Provide the path to the IndentiaDB server executable in `IG_BIN` or install
`indentiagraph` on PATH. The harness creates a new local store, service token,
login credentials and tenant. It runs without a shared database.

```sh
bash scripts/indentiadb/check-dependencies.sh
cargo test --locked -p arsenal-store --lib --features test-support
node scripts/indentiadb/check-plans.cjs
node scripts/indentiadb/registry-e2e.mjs --with-engine \
  cargo test --locked -p arsenal-store --lib --features test-support durable_registry -- --ignored
cargo build --locked -p arsenal-backend --bin arsenal
cargo build --locked -p arsenal-store --bin arsenal-import
node scripts/indentiadb/registry-e2e.mjs
node scripts/indentiadb/registry-e2e.mjs --with-index
node scripts/indentiadb/peer-replication-e2e.mjs
cargo test --locked -p arsenal-store --lib full_import_e2e -- --ignored --nocapture
```

The index runs need the search API on port 9200, which IndentiaDB Community
Edition does not have. Set `INDENTIADB_TEST_EDITION=community` when `IG_BIN` is a
Community build: the harness then skips the index runs and leaves out the
settings that edition refuses.

The durable registry suite includes a synthetic snapshot from the final source
schema, covering all 316 source tables. It imports 317 rows into a fresh
graph, opens a new connection and compares all 2,892 source values, including
binary columns, null booleans, arrays and normalized timestamps. The target
has one additional table for migration history.

`peer-replication-e2e.mjs` starts two engines and two registries and replicates
container images from one to the other through a relay that cuts one transfer.
Arsenal refuses loopback peers, so the relay listens on the machine's private
IPv4 address for the duration of the run.

The first API run keeps the optional search listener disabled. It creates
five repositories through the API and uploads six files to the Maven, npm
and generic repositories. It uses `tar` on PATH to generate npm archives.
It also submits a background deletion for a separate disposable repository.
After a cold restart it checks the completed job, the absence of the deleted
repository and each retained file by checksum, ID and content.
This tests storage and search, not installation by package clients. The second
starts that listener on loopback, checks the index count directly and finds
`log4j` via the misspelling `log4k`. It fails if quick search uses the
catalog after an index error. Both runs upload a private file, compare
identifiers and bytes across a cold restart, check a pre-restart session,
and grant and revoke access through two separate registry processes. They
also query the five example supply chain reports using the graph client
and check that search and readiness fail when IndentiaDB stops.

The last test generates a source-format snapshot in memory with a randomly
chosen password, a private repository, a network-restricted grant, an artifact
and a pending scan. It pipes the snapshot to the release importer in two
fresh tenants. The indexed run waits for the imported artifact to appear
before uploading anything. Both runs log in with the original credentials,
compare the artifact ID, SHA-256 and bytes before and after restart, then
revoke the original grant and check the same reader session again. Override
the default debug executable paths with `ARSENAL_TEST_BIN` and
`ARSENAL_TEST_IMPORTER` when using a custom Cargo target directory.

For CI, the workflow extracts `indentiagraph` from the public IndentiaDB Community Edition image for
each test runner. To use a separately provisioned executable, set the
`INDENTIADB_TEST_BINARY` workflow variable to its absolute path. The harness
creates its own tenant and short-lived credentials. It must never point to a
shared installation.

The statement check parses the extracted queries and tries them against the
fixture with null parameters. Each statement check is rolled back. It reports lease
operations and required inputs separately. Dynamic queries, correct result
values with real inputs and application request paths need separate tests.
Test the full API separately. The in-memory projection must fit in each
replica, writes to a tenant contend on one head, and cold replay grows with
revision history. The importer limits a serialized row to 16 MiB. Benchmark
the expected working set, concurrent writers, restart time and engine request
limits before production use. Deleting a record does not erase older graph
revisions. Apply a retention and backup policy that accounts for this.

## Rehearse a cutover

Before the freeze, choose a private artifact and record its ID, path, byte
length, SHA-256, repository, owner and a reader with an existing grant.
Include a user without the grant and a pending job. Keep credentials in a secret manager.
Use an isolated copy of the object store. Disable external side effects
such as mail and webhook delivery during rehearsal.

1. Compare the export counts and the importer's verified count. A second
   attempt at the same tenant must fail without changing its head.
2. Stop the source services. Log in using the original account, look up the
   artifact by name and checksum and compare the ID and downloaded bytes.
   Check that the other account cannot find or download it.
3. Restart IndentiaDB and Arsenal. Repeat the checks, then remove the grant.
   Reuse the reader's access token on another replica. It must no longer see
   the artifact. Repeat with membership of a group that grants read access.
4. Confirm the original pending job can be claimed by just one worker.
   Compare the resulting status and affected artifact with the source record.
5. Test each format and authentication provider used by the installation.
   Measure recovery time and throughput with a representative dataset.
   Keep the source backup until both data and service behavior are accepted.
