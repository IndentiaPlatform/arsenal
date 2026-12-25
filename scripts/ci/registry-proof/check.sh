#!/usr/bin/env bash
# Shared assertions for Buildah registry acceptance jobs. No registry access.
set -euo pipefail
export LC_ALL=C

die() {
  printf 'Registry proof: %s\n' "$1" >&2
  exit 1
}

digest() {
  awk 'NR > 1 || length($0) != 71 || $0 !~ /^sha256:[0-9a-f]+$/ {exit 1}
       {value=$0}
       END {if (NR != 1) exit 1; print value}' "$1"
}

case ${1:-} in
  repo)
    [[ $# == 4 && $3 =~ ^[0-9]+$ && $4 =~ ^[a-z0-9]+(-[a-z0-9]+)*$ ]] || die 'repo CACHE_PREFIX PROJECT_ID REF_SLUG'
    # Buildah derives layer keys from content. A project and ref, rather
    # than a pipeline ID, own the cache across successive pipelines.
    printf '%s/project-%s/%s\n' "${2%/}" "$3" "$4"
    ;;
  log)
    [[ $# == 4 || $# == 5 ]] || die 'log publish|reuse|changed BUILD_LOG CACHE_REPO [SOURCE_MARKER]'
    case $2 in
      changed) [[ ${5:-} =~ ^ARSENAL_SOURCE_[A-Za-z0-9_]+$ ]] || die 'missing source marker' ;;
      publish|reuse) ;;
      *) die 'unknown mode' ;;
    esac
    [[ -s $3 && -n $4 ]] || die 'missing build log or cache repository'
    awk -v mode="$2" -v repo="$4" -v marker="${5:-}" -f "$(dirname "$0")/cache.awk" "$3"
    ;;
  healthy)
    [[ $# == 2 && -s $2 ]] || die 'healthy LOG'
    awk '{
        line = tolower($0)
        if (line ~ /(^|[^a-z])(http(\/[0-9.]+)?|status( code)?)[ :=\t]+5[0-9][0-9]([^0-9]|$)/ ||
            line ~ /(^|[^0-9])5[0-9][0-9] (internal server error|bad gateway|service unavailable|gateway timeout)/ ||
            line ~ /failed,[[:space:]]*retrying/) bad = 1
      } END{exit bad}' "$2" ||
      die "retry or registry error in $2"
    ;;
  digest)
    [[ $# == 2 ]] || die 'digest IMAGE_DIGEST'
    digest "$2" || die 'invalid image digest'
    ;;
  same|different)
    [[ $# == 3 ]] || die 'same|different PUBLISHED_DIGEST CANDIDATE_DIGEST'
    first=$(digest "$2") || die 'invalid published digest'
    next=$(digest "$3") || die 'invalid candidate digest'
    if [[ $1 == same ]]; then
      [[ $first == "$next" ]] || die 'identical source produced a different manifest'
    else
      [[ $first != "$next" ]] || die 'changed source produced the original manifest'
    fi
    ;;
  *) die 'expected repo, log, healthy, digest, same or different' ;;
esac
