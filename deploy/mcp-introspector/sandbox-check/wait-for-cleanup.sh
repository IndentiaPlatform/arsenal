#!/bin/sh
set -eu

engine=${1:-docker}
label=com.artifactkeeper.mcp-sandbox

# After a guest exits, the daemon can take a few seconds to remove it.
for attempt in $(seq 1 16); do
  containers=$("$engine" ps -aq --filter "label=$label")
  networks=$("$engine" network ls -q --filter "label=$label")
  if [ -z "$containers" ] && [ -z "$networks" ]; then
    exit 0
  fi
  [ "$attempt" -eq 16 ] || sleep 1
done

printf 'Sandbox cleanup incomplete. Containers [%s], networks [%s]\n' "$containers" "$networks" >&2
exit 1
