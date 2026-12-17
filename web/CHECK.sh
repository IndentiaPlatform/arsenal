#!/usr/bin/env bash
# Arsenal web UI quality gate: install, typecheck, lint, unit tests, build.
set -euo pipefail
cd "$(dirname "$0")"

step() { printf '\n==> %s\n' "$*"; }

step "pnpm install --frozen-lockfile"
pnpm install --frozen-lockfile

step "inventory"
pnpm run inventory

step "typecheck"
pnpm run typecheck

step "lint"
pnpm run lint

step "vitest run"
pnpm exec vitest run

step "build"
pnpm run build

printf '\nCHECK OK\n'
