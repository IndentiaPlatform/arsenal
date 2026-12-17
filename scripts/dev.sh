#!/usr/bin/env bash
# Start the local development stack.
#
# Usage:
#   bws run -- ./scripts/dev.sh start|stop|reset|setup
# Reset only removes the local Compose volumes. It never erases a remote tenant.

set -euo pipefail
cd "$(dirname "$0")/.."

COMPOSE_FILE="docker-compose.local-dev.yml"

case "${1:-start}" in
  start)
    docker compose -f "$COMPOSE_FILE" up -d --build
    ;;

  stop)
    echo "==> Stopping local-dev stack..."
    docker compose -f "$COMPOSE_FILE" down
    ;;

  reset)
    echo "==> Resetting local-dev stack (local volumes only)..."
    docker compose -f "$COMPOSE_FILE" down -v
    exec "$0" start
    ;;

  setup)
    echo "==> Enabling git hooks..."
    exec ./scripts/setup-hooks.sh
    ;;

  *)
    echo "Usage: $0 {start|stop|reset|setup}"
    exit 1
    ;;
esac
