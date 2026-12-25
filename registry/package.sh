#!/bin/sh
# Build the standalone runtime from an explicit allowlist. No source database
# tools, exported state, local secrets or build caches belong in this tarball.
set -eu
cd "$(dirname "$0")/.."
export COPYFILE_DISABLE=1
exec tar -czf - LICENSE LICENSE-MIT NOTICE THIRD_PARTY_NOTICES THIRD_PARTY_NOTICES.rust THIRD_PARTY_NOTICES.npm \
  docs/indentiadb.md docs/model-hub.md registry/example.json \
  registry/accounts.mjs registry/catalog.mjs registry/cli.mjs registry/cyclonedx.mjs \
  registry/graph.mjs registry/indentiadb.mjs registry/jobs.mjs registry/objects.mjs registry/server.mjs registry/search.mjs registry/scans.mjs \
  registry/state.mjs registry/model-sync.mjs registry/model-git.mjs registry/workloads.mjs \
  backend/src/api/handlers/supply_chain/applications.rq \
  backend/src/api/handlers/supply_chain/licenses.rq \
  backend/src/api/handlers/supply_chain/rebuilds.rq \
  backend/src/api/handlers/supply_chain/rejected.rq \
  backend/src/api/handlers/supply_chain/suppliers.rq
