#!/usr/bin/env bash
# Licence gate for the dependency graph.
#
# 1. cargo-deny evaluates every crate in Cargo.lock against deny.toml (allow
#    list + the sigstore-protobuf-specs-derive licence-file exception).
# 2. The generated Rust notice bundle must match Cargo.lock; if a dependency
#    bump changed the graph, regenerate THIRD_PARTY_NOTICES.rust with
#    `python3 scripts/ci/generate-rust-notices.py`.
set -euo pipefail
cd "$(dirname "$0")/../.."

cargo deny check licenses
python3 scripts/ci/generate-rust-notices.py --check

if [ -f THIRD_PARTY_NOTICES.npm ] && [ -d web/node_modules ]; then
  python3 scripts/ci/generate-web-notices.py --check
else
  echo "web/node_modules not installed; skipped THIRD_PARTY_NOTICES.npm check"
fi
