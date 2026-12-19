#!/usr/bin/env bash
# Make the IndentiaDB executable available to the isolated CI test harness.
set -euo pipefail

binary="${INDENTIADB_TEST_BINARY:-}"
if [[ -n "$binary" ]]; then
  if [[ ! -x "$binary" ]]; then
    echo "INDENTIADB_TEST_BINARY is not executable: $binary" >&2
    exit 1
  fi
else
  image="${INDENTIADB_TEST_IMAGE:-ghcr.io/indentiaplatform/indentiadb:e3232f8a2a4dcc919aa2b1eec7df26adbb52a3a9}"
  binary="${RUNNER_TEMP:-${TMPDIR:-/tmp}}/indentiagraph"
  container=""
  cleanup() {
    if [[ -n "$container" ]]; then
      docker rm -f "$container" >/dev/null 2>&1 || true
    fi
  }
  trap cleanup EXIT

  container="$(docker create "$image")"
  rm -f "$binary"
  docker cp "$container:/usr/local/bin/indentiagraph" "$binary"
  chmod 0755 "$binary"
  docker rm "$container" >/dev/null
  container=""
  docker image rm "$image" >/dev/null 2>&1 || true
fi

if [[ ! -x "$binary" ]]; then
  echo "IndentiaDB test executable is not executable: $binary" >&2
  exit 1
fi

if [[ -n "${GITHUB_ENV:-}" ]]; then
  printf 'IG_BIN=%s\n' "$binary" >> "$GITHUB_ENV"
else
  printf '%s\n' "$binary"
fi
