#!/bin/bash
# Full E2E test script for Dart Pub upload
# Starts infrastructure, runs backend, executes test, captures results, cleans up
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
REGISTRY_URL="${REGISTRY_URL:-http://localhost:8080}"
PUB_REPO_KEY="${PUB_REPO_KEY:-test-dart-pub}"
ADMIN_USER="${ADMIN_USER:-admin}"
# Throwaway e2e admin credential: the value is defined once, in the
# repository-root .env.test (#3490). Absent inside an e2e container, where
# compose has already injected the same variables from the same file.
_ak_test_env="$(dirname "$0")/../lib/test-env.sh"
# shellcheck source=/dev/null
[ -r "$_ak_test_env" ] && . "$_ak_test_env"
ADMIN_PASS="${ADMIN_PASS:-${AK_TEST_ADMIN_PASSWORD:-}}"
BACKEND_PID=""


cleanup() {
  echo ""
  echo "==> Cleaning up..."
  if [ -n "$BACKEND_PID" ] && kill -0 "$BACKEND_PID" 2>/dev/null; then
    kill "$BACKEND_PID" 2>/dev/null || true
    wait "$BACKEND_PID" 2>/dev/null || true
    echo "  Backend stopped (PID $BACKEND_PID)"
  fi
}
trap cleanup EXIT

echo "=============================================="
echo "Dart Pub Upload — Full E2E Test"
echo "=============================================="
echo ""

# ---- Step 1: Verify the disposable tenant ----
: "${INDENTIADB_URL:?Supply an isolated IndentiaDB URL}" "${ARSENAL_TENANT:?Set a disposable tenant}" "${INDENTIADB_TOKEN:?Supply a tenant token}"
source "$(dirname "${BASH_SOURCE[0]}")/../indentiadb/fixture.sh"
registry_fixture check

# ---- Step 2: Start backend ----
echo ""
echo "==> [2/3] Starting backend..."
cd "$REPO_ROOT"

export STORAGE_PATH="$REPO_ROOT/target/pub-fixtures/$ARSENAL_TENANT"
export ADMIN_PASSWORD="${AK_TEST_ADMIN_PASSWORD:-}"
export HOST="0.0.0.0"
export AK_WEBHOOK_SECRET_KEY="$(openssl rand -base64 32)"

cargo run --bin arsenal &
BACKEND_PID=$!
echo "  Backend PID: $BACKEND_PID"

echo "  Waiting for backend to be healthy (first build can take several minutes)..."
for i in $(seq 1 600); do
  if curl -sf "$REGISTRY_URL/health" >/dev/null 2>&1; then
    echo "  Backend is ready at $REGISTRY_URL"
    break
  fi
  if ! kill -0 "$BACKEND_PID" 2>/dev/null; then
    echo "  ❌ Backend process died. Check cargo output above."
    exit 1
  fi
  if [ "$i" -eq 600 ]; then
    echo "  ❌ Backend failed to start within 10 minutes"
    exit 1
  fi
  sleep 1
done

# ---- Step 3: Run test ----
echo ""
echo "==> [3/3] Running Dart Pub E2E test..."
echo "=============================================="
REGISTRY_URL="$REGISTRY_URL" \
PUB_REPO_KEY="$PUB_REPO_KEY" \
ADMIN_USER="$ADMIN_USER" \
ADMIN_PASS="$ADMIN_PASS" \
  bash "$SCRIPT_DIR/test-pub.sh"
TEST_EXIT=$?

echo ""
echo "=============================================="
if [ "$TEST_EXIT" -eq 0 ]; then
  echo "✅ FULL E2E TEST PASSED"
else
  echo "❌ FULL E2E TEST FAILED (exit code: $TEST_EXIT)"
fi
echo "=============================================="

exit $TEST_EXIT
