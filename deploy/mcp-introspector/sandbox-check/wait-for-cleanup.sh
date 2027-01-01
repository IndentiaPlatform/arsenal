#!/bin/sh
set -eu

engine=${1:-docker}
label=com.artifactkeeper.mcp-sandbox

# Docker can still list an exited guest for tens of seconds on busy storage.
retries=60
for attempt in $(seq 0 "$retries"); do
  containers=$("$engine" ps -aq --filter "label=$label")
  networks=$("$engine" network ls -q --filter "label=$label")
  if [ -z "$containers" ] && [ -z "$networks" ]; then
    exit 0
  fi
  [ "$attempt" -eq "$retries" ] || sleep 1
done

printf 'Sandbox cleanup incomplete. Containers [%s], networks [%s]\n' "$containers" "$networks" >&2
exit 1
