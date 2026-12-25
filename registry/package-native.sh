#!/bin/sh
# Package the platform-specific Rust HTTP service, shared CLI and worker.
# Staging stays private. No database exports, tests or unrelated target files.
set -eu
cd "$(dirname "$0")/.."
binary=${ARSENAL_NATIVE_BIN:-target/release/arsenal-indentiadb}
test -x "$binary" || { echo "Build arsenal-indentiadb or set ARSENAL_NATIVE_BIN" >&2; exit 1; }
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
export COPYFILE_DISABLE=1
sh registry/package.sh > "$stage/base.tar.gz"
tar -xzf "$stage/base.tar.gz" -C "$stage"
rm "$stage/base.tar.gz"
mkdir "$stage/bin"
install -m 755 "$binary" "$stage/bin/arsenal-indentiadb"
tar -czf - -C "$stage" .
