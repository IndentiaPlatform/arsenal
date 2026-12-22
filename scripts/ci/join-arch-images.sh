#!/usr/bin/env bash
# Record one architecture of an image, and publish the multi-arch tags once both
# architectures of the same commit exist.
#
# amd64 is built by GitHub Actions and arm64 by GitLab CI, and neither can wait
# for the other. Both run this script after their build: it first pushes
# `build-<arch>-<sha>` and then looks for the other one. The side that finishes
# last therefore always finds both. When both finish together, both write the
# same manifest list.
#
# Usage: join-arch-images.sh <image> <amd64|arm64> <digest> <full sha> <tag>...
#   image   without a tag, for example ghcr.io/indentiaplatform/arsenal-web
#   digest  sha256:... of the image just pushed
#   tag     tags for the multi-arch image, for example latest sha-0123456
set -euo pipefail

die() { echo "ERROR: $*" >&2; exit 1; }

[ "$#" -ge 5 ] || die "usage: $0 <image> <amd64|arm64> <digest> <full sha> <tag>..."
image=$1 arch=$2 digest=$3 sha=$4
shift 4

case "$arch" in
  amd64) other=arm64 ;;
  arm64) other=amd64 ;;
  *) die "unknown architecture: $arch" ;;
esac
[[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || die "not a digest: $digest"
[[ "$sha" =~ ^[0-9a-f]{40}$ ]] || die "not a full commit SHA: $sha"

docker buildx imagetools create -t "${image}:build-${arch}-${sha}" "${image}@${digest}"

# Only a missing tag means "not built yet". A login or network error must fail,
# or the multi-arch tags would silently never appear.
if ! out=$(docker buildx imagetools inspect "${image}:build-${other}-${sha}" 2>&1); then
  if grep -qiE 'not found|manifest unknown' <<<"$out"; then
    echo "${image}: ${other} of ${sha} is not there yet; its build publishes the multi-arch tags"
    exit 0
  fi
  echo "$out" >&2
  die "could not look up ${image}:build-${other}-${sha}"
fi

args=()
for tag in "$@"; do args+=(-t "${image}:${tag}"); done
docker buildx imagetools create "${args[@]}" \
  "${image}:build-amd64-${sha}" "${image}:build-arm64-${sha}"

out=$(docker buildx imagetools inspect "${image}:$1")
echo "$out"
for platform in linux/amd64 linux/arm64; do
  grep -qE "Platform: +${platform}" <<<"$out" || die "${image}:$1 has no ${platform}"
done
