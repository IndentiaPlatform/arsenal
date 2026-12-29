#!/usr/bin/env bash
# Cancellation must reach the command, reap its engine and remove the test state.
set -euo pipefail
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/state"
ln -s "$(command -v "${IG_BIN:-indentiagraph}")" "$tmp/engine"
cat > "$tmp/probe" <<'PROBE'
#!/usr/bin/env bash
set -eu
dir="$(dirname "$0")"
[[ -n "$RUNNER_TRACKING_ID" && -z "${TEST_PRIVATE_ENV:-}" ]]
echo "$$" > "$dir/pid"
exec "$dir/engine" "$@"
PROBE
chmod +x "$tmp/probe"
export RUNNER_TRACKING_ID="${RUNNER_TRACKING_ID:-local-test}" TEST_PRIVATE_ENV=private
export IG_BIN="$tmp/probe" ARSENAL_TEST_STATE_DIR="$tmp/state"
unset ARSENAL_TEST_KEEP_LOGS
status=0
node scripts/indentiadb/registry-e2e.mjs --with-engine bash -s -- "$tmp" <<'CANCEL' || status=$?
  touch "$1/started"
  kill -TERM "$PPID"
  exec sleep 5
CANCEL
[[ -s "$tmp/pid" && -f "$tmp/started" && "$status" == 1 ]]
! kill -0 "$(cat "$tmp/pid")" 2>/dev/null || { echo "Test engine still running"; exit 1; }
[[ -z "$(ls -A "$tmp/state")" ]]
echo "Engine cancellation cleanup passed"
