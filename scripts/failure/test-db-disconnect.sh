#!/usr/bin/env bash
# Disconnect only the throwaway engine created for the authenticated test.
set -euo pipefail
cd "$(dirname "$0")/../.."
exec node scripts/indentiadb/registry-e2e.mjs
