#!/usr/bin/env bash
# Make the IndentiaDB executable available to the isolated CI test harness.
set -euo pipefail

binary="${INDENTIADB_TEST_BINARY:-}"
edition=enterprise
if [[ -n "$binary" ]]; then
  if [[ ! -x "$binary" ]]; then
    echo "INDENTIADB_TEST_BINARY is not executable: $binary" >&2
    exit 1
  fi
else
  image="${INDENTIADB_TEST_IMAGE:-ghcr.io/indentiaplatform/indentiadb:d4158d123e6e58f2fcc262f6366ffe9a2c65f64f}"
  # The image is the Community Edition; registry-e2e.mjs configures it as such.
  edition=community
  binary="${RUNNER_TEMP:-${TMPDIR:-/tmp}}/indentiagraph"
  container=""
  cleanup() {
    if [[ -n "$container" ]]; then
      docker rm -f "$container" >/dev/null 2>&1 || true
    fi
  }
  trap cleanup EXIT

  # The image is private. INDENTIADB_REGISTRY_TOKEN is the job token (it
  # needs `packages: read` and Actions access to the indentiadb package) or a
  # read:packages token in the INDENTIADB_PULL_TOKEN secret. Without one the
  # pull is anonymous and only works where the host is already logged in.
  if [[ -n "${INDENTIADB_REGISTRY_TOKEN:-}" ]]; then
    printf '%s' "$INDENTIADB_REGISTRY_TOKEN" |
      docker login "${image%%/*}" -u "${GITHUB_ACTOR:-indentiadb-ci}" --password-stdin >/dev/null
  fi
  if ! docker pull --quiet "$image" >/dev/null; then
    echo "::error title=IndentiaDB test image not readable::docker pull $image failed. Give this repository read access to the indentiadb package (package settings, Manage Actions access) or store a read:packages token as the INDENTIADB_PULL_TOKEN secret." >&2
    exit 1
  fi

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
  printf 'IG_BIN=%s\nINDENTIADB_TEST_EDITION=%s\n' "$binary" "$edition" >> "$GITHUB_ENV"
  # Avoid shared-disk stalls while the disposable test engine initializes.
  if [[ "${RUNNER_ENVIRONMENT:-}" == self-hosted && -d /dev/shm && -w /dev/shm ]]; then
    printf 'ARSENAL_TEST_STATE_DIR=/dev/shm\n' >> "$GITHUB_ENV"
  fi
else
  printf '%s\n' "$binary"
fi
