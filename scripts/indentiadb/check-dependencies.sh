#!/usr/bin/env bash
# Guard both the full registry and its standalone CLI/API distribution.
set -euo pipefail
cd "$(dirname "$0")/../.."
tree=$(cargo tree --locked -p arsenal-backend -p arsenal-store -p arsenal-indentiadb -e normal,build,dev --prefix none --format '{p}')
if grep -Ei '^(sqlx(-[^ ]*)?|postgres(-[^ ]*)?|tokio-postgres|diesel-postgres|opensearch|libpq(-sys)?) ' <<<"$tree"; then
  echo 'A retired database dependency is reachable from Arsenal' >&2
  exit 1
fi
shopt -s nullglob
runtime=(.env.example docker-compose*.yml docker/Dockerfile.backend*
  deploy/*/*compose*.y*ml proof/compose*.y*ml scripts/*/*compose*.y*ml
  .github/workflows/*.y*ml scripts/dev.sh scripts/install.sh)
if grep -niE '^[[:space:]]*[^#[:space:]].*(postgres(ql)?(:|/)|pg_isready|SQLX_OFFLINE|opensearch:)|(^|[^[:alnum:]_])(DATABASE_URL|POSTGRES_[A-Z_]+|OPENSEARCH_[A-Z_]+)[=:]' "${runtime[@]}"; then
  echo 'A retired database is still configured in a runtime image or stack' >&2
  exit 1
fi
echo 'Registry dependencies and deployment manifests passed'
