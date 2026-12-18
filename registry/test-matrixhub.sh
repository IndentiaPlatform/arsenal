#!/bin/sh
# Test upstream handlers without patching or running the MatrixHub application.
set -eu
cd "$(dirname "$0")/.."
: "${MATRIXHUB_CHECKOUT:?Set MATRIXHUB_CHECKOUT to a local MatrixHub checkout}"
: "${ARSENAL_NATIVE_BIN:?Set ARSENAL_NATIVE_BIN to the absolute path of arsenal-indentiadb}"
: "${ARSENAL_TEST_DB:?Set ARSENAL_TEST_DB to a disposable IndentiaDB loopback URL}"
test -x "$ARSENAL_NATIVE_BIN"
test -f "$MATRIXHUB_CHECKOUT/internal/apiserver/handler/hf/handler_test.go"
work=$(mktemp -d)
export BRIDGE="$work/upstream"
trap 'touch "$BRIDGE.end"; if [ -n "${pid:-}" ]; then wait "$pid" || true; fi; rm -rf "$work"' EXIT
node --input-type=module - "$work/overlay.json" <<'JS'
import {writeFileSync} from "node:fs";
import {resolve} from "node:path";
const test = resolve(process.env.MATRIXHUB_CHECKOUT,"internal/apiserver/handler/hf/arsenal_bridge_test.go");
writeFileSync(process.argv[2], JSON.stringify({Replace:{[test]:resolve("registry/testdata/matrixhub_test.go")}}));
JS
(
 cd "$MATRIXHUB_CHECKOUT"
 exec go test -overlay="$work/overlay.json" -timeout 32m -count=1 -run '^TestArsenalBridge$' ./internal/apiserver/handler/hf
) &
pid=$!
while ! test -s "$BRIDGE"; do
  kill -0 "$pid" 2>/dev/null || { echo "MatrixHub bridge exited before readiness" >&2; exit 1; }
  sleep 1
done
ARSENAL_TEST_MATRIXHUB="$(cat "$BRIDGE")" node --test registry/models.test.mjs
touch "$BRIDGE.end"
wait "$pid"
pid=
