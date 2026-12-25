#!/usr/bin/env bash
#
# Regression gate for #4481: every first-party image in the stock compose
# stack follows the documented version pin.
#
# The stock stack once documented one pin variable while two of its images were
# hardcoded to `:latest`, so a "pinned" stack still pulled whatever `latest`
# was. Arsenal's backend, OpenSCAP and web images are built from the same
# revision and released together.
#
# Invariants for docker-compose.yml:
#   - the arsenal-backend, arsenal-openscap and arsenal-web images are tagged
#     ${ARSENAL_VERSION:-latest}
#   - no other ghcr.io/indentiaplatform image is left on a literal tag
# and .env.example documents ARSENAL_VERSION.
#
# Usage: check-compose-version-pins.sh [compose-file] [env-example]

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
COMPOSE="${1:-$ROOT/docker-compose.yml}"
ENV_EXAMPLE="${2:-$ROOT/.env.example}"

python3 - "$COMPOSE" "$ENV_EXAMPLE" <<'PY'
import re
import sys

import yaml

compose_path, env_path = sys.argv[1:3]
PIN = "${ARSENAL_VERSION:-latest}"
RELEASED_TOGETHER = {"arsenal-backend", "arsenal-openscap", "arsenal-web"}

with open(compose_path, encoding="utf-8") as f:
    compose = yaml.safe_load(f)

errors = []
seen = set()
for name, service in (compose.get("services") or {}).items():
    image = str((service or {}).get("image") or "")
    m = re.fullmatch(r"ghcr\.io/indentiaplatform/([a-z0-9-]+):(.+)", image)
    if not m:
        continue
    repo, tag = m.groups()
    if repo in RELEASED_TOGETHER:
        seen.add(repo)
        if tag != PIN:
            errors.append(f"{compose_path}: service {name!r} uses {image!r}; tag must be {PIN}")
    elif not tag.startswith("${"):
        errors.append(
            f"{compose_path}: service {name!r} pins {image!r} to a literal tag; "
            "it ignores every documented version variable"
        )

for repo in sorted(RELEASED_TOGETHER - seen):
    errors.append(f"{compose_path}: no service runs the {repo} image")

with open(env_path, encoding="utf-8") as f:
    if not re.search(r"^ARSENAL_VERSION=", f.read(), re.M):
        errors.append(f"{env_path}: ARSENAL_VERSION is not documented")

if errors:
    for e in errors:
        print(f"FAIL: {e}", file=sys.stderr)
    sys.exit(1)
print("OK: backend, openscap and web follow ARSENAL_VERSION")
PY
