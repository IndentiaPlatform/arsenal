#!/usr/bin/env bash
# Start the root docker-compose.yml the way the README tells a new user to, with
# the published images only, and use the registry: sign in, create a repository,
# upload, download, and read the file back after a restart.
#
# Usage: compose-smoke.sh
# Honours the variables docker-compose.yml reads (ARSENAL_VERSION,
# INDENTIADB_IMAGE, HTTPS_PORT, ...). Removes the stack and its volumes at the
# end, so never run it next to a stack you want to keep.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
base="https://localhost:${HTTPS_PORT:-30443}"
work=$(mktemp -d)

# container_name is fixed in the compose file, so another stack on this host
# would be reused or broken, and then removed below.
if docker ps -a --format '{{.Names}}' | grep -qx arsenal-backend; then
  echo "ERROR: an Arsenal stack already exists on this host" >&2
  exit 1
fi

finish() {
  rc=$?
  if [ "$rc" -ne 0 ]; then
    docker compose ps -a || true
    docker compose logs --no-color --tail 80 || true
  fi
  docker compose down -v --timeout 20 >/dev/null 2>&1 || true
  rm -rf "$work"
  exit "$rc"
}
trap finish EXIT

wait_ready() {
  for _ in $(seq 1 90); do
    if curl -fsSk -o /dev/null "$base/readyz" 2>/dev/null; then return 0; fi
    sleep 2
  done
  echo "ERROR: $base/readyz did not answer within 3 minutes" >&2
  return 1
}

# Without this, compose builds a missing image from the checkout and hides that
# it was never published.
echo "== pull the published images"
docker compose pull --quiet
for image in $(docker compose config --images | sort -u); do
  printf '%s %s\n' "$(docker image inspect -f '{{.Os}}/{{.Architecture}}' "$image")" "$image"
done

echo "== start"
docker compose up -d --no-build
wait_ready

echo "== sign in"
sign_in() {
  jq -n --arg p "$1" '{username: "admin", password: $p}' |
    curl -fsSk "$base/api/v1/auth/login" -H 'Content-Type: application/json' -d @- | jq -er .access_token
}
password=$(docker compose exec -T backend head -n1 /data/storage/admin.password)
token=$(sign_in "$password")
# The API stays locked until the generated password is replaced.
new_password="Smoke-$(head -c 24 /dev/urandom | base64 | tr -dc 'A-Za-z0-9')-9"
jq -n --arg c "$password" --arg n "$new_password" '{current_password: $c, new_password: $n}' |
  curl -fsSk -H "Authorization: Bearer $token" "$base/api/v1/users/me/password" \
    -H 'Content-Type: application/json' -o /dev/null -d @-
token=$(sign_in "$new_password")
auth=(-H "Authorization: Bearer $token")

echo "== web UI"
curl -fsSk "$base/" | grep -qi '<html'

echo "== create a repository, upload and download"
curl -fsSk "${auth[@]}" "$base/api/v1/repositories" -H 'Content-Type: application/json' -o /dev/null \
  -d '{"key":"smoke","name":"Smoke","format":"generic","repo_type":"local"}'
head -c 262144 /dev/urandom > "$work/up"
file="$base/api/v1/repositories/smoke/artifacts/dir/file.bin"
curl -fsSk "${auth[@]}" -X PUT --data-binary "@$work/up" -H 'Content-Type: application/octet-stream' -o /dev/null "$file"
download="$base/api/v1/repositories/smoke/download/dir/file.bin"
curl -fsSk "${auth[@]}" -o "$work/down" "$download"
cmp "$work/up" "$work/down"

echo "== restart and read it back"
# Not `docker compose restart`: the backend shares IndentiaDB's network
# namespace and cannot restart while that container is still stopped.
docker compose down --timeout 20
docker compose up -d --no-build
wait_ready
curl -fsSk "${auth[@]}" -o "$work/again" "$download"
cmp "$work/up" "$work/again"

echo "Arsenal starts and works on $(docker version -f '{{.Server.Os}}/{{.Server.Arch}}')"
