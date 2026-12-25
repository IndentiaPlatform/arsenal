#!/usr/bin/env bash
# Run only on a protected, isolated GitLab runner. See docs/registry-builds.md.
set -euo pipefail
umask 077

refuse() {
  printf 'Arsenal image build refused: %s\n' "$1" >&2
  exit 1
}

[[ ${CI_PIPELINE_SOURCE:-} == api && ${CI_COMMIT_REF_PROTECTED:-} == true ]] || refuse "expected a protected API pipeline"
[[ ${CI_COMMIT_BRANCH:?} == "${ARSENAL_ALLOWED_BRANCH:?}" ]] || refuse "branch outside runner policy"
[[ ${ARSENAL_PLAN:?} == "${ARSENAL_ALLOWED_PLAN:?}" ]] || refuse "plan outside runner policy"
[[ ${ARSENAL_IMAGE:?} == "${ARSENAL_ALLOWED_IMAGE:?}" ]] || refuse "image outside runner policy"
[[ ${ARSENAL_DOCKERFILE:?} == "${ARSENAL_ALLOWED_DOCKERFILE:?}" ]] || refuse "Dockerfile outside runner policy"
[[ ${CI_COMMIT_SHA:?} == "${ARSENAL_COMMIT:?}" ]] || refuse "source branch moved"
[[ $CI_COMMIT_SHA =~ ^([a-f0-9]{40}|[a-f0-9]{64})$ ]] || refuse "invalid revision"
[[ ${ARSENAL_REGISTRY:?} =~ ^[a-zA-Z0-9][a-zA-Z0-9.-]*(:[0-9]+)?$ ]] || refuse "invalid registry"
[[ $ARSENAL_DOCKERFILE =~ ^[a-zA-Z0-9_][a-zA-Z0-9._-]*(/[a-zA-Z0-9_][a-zA-Z0-9._-]*)*$ ]] || refuse "invalid Dockerfile path"

work=$(mktemp -d)
work=$(realpath "$work")
trap 'rm -rf -- "$work"' EXIT
authfile="$work/auth.json"
context="$work/context"
mkdir "$context"
# No runner checkout metadata, auth file or previous job artifacts in COPY.
git archive "$CI_COMMIT_SHA" | tar -xf - -C "$context"
dockerfile="$context/$ARSENAL_DOCKERFILE"
[[ -f $dockerfile && $(realpath "$dockerfile") == "$dockerfile" ]] || refuse "Dockerfile missing or symlinked"
image="$ARSENAL_REGISTRY/$ARSENAL_IMAGE:$CI_COMMIT_SHA"
printf '%s' "${ARSENAL_BUILD_TOKEN:?}" | buildah login --authfile "$authfile" --username "${ARSENAL_BUILD_USER:?}" --password-stdin "$ARSENAL_REGISTRY"
unset ARSENAL_BUILD_TOKEN

buildah bud --authfile "$authfile" --pull=always --file "$dockerfile" --tag "$image" "$context"
buildah push --authfile "$authfile" --digestfile "$work/digest" "$image" "docker://$image"
digest=$(cat "$work/digest")
[[ $digest =~ ^sha256:[a-f0-9]{64}$ ]] || refuse "registry did not return a sha256 digest"
rm -f -- image.digest
printf '%s\n' "$digest" > image.digest
printf 'Published %s@%s\n' "${image%:*}" "$digest"
