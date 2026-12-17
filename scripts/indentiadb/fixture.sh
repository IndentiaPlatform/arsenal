# Run inside the same disposable IndentiaDB tenant as the application under test.
registry_fixture() {
  local root
  root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)" || return
  cargo run --quiet --locked --manifest-path "$root/Cargo.toml" -p arsenal-store \
    --example registry-fixture -- "$@"
}
