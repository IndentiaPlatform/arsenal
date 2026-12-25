#!/usr/bin/env bash
# Build, publish and consume a digest from fresh Buildah stores. Supply a
# minimal context and an existing auth file from the CI job, outside it.
set -euo pipefail

mode=${1:?publish, reuse or changed}
source_dir=${2:?context}
base_image=${3:?base image}
image_name=${4:?image name without tag}
cache_prefix=${5:?cache repository prefix}
case $mode in publish|reuse|changed) ;; *) exit 2 ;; esac
[[ ${CI_JOB_ID:?} =~ ^[0-9]+$ && ${CI_PIPELINE_ID:?} =~ ^[0-9]+$ ]]
[[ -s ${REGISTRY_AUTH_FILE:?} ]]
umask 077
# GitLab fetches upstream artifacts in the working directory. Do not retain
# the previous job's evidence if the next command fails before producing it.
rm -f -- build.log push.log pull.log verify.log image.digest
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
checker="$(cd "$(dirname "$0")" && pwd)/check.sh"
cache=$(bash "$checker" repo "$cache_prefix" "${CI_PROJECT_ID:?}" "${CI_COMMIT_REF_SLUG:?}")
image="$image_name:$CI_PIPELINE_ID-$mode"
marker="ARSENAL_SOURCE_${CI_PIPELINE_ID}_${CI_JOB_ID}"
mkdir "$work/context"
cp -R "$source_dir/." "$work/context/"
cache_args=(--cache-from "$cache")
expected=$mode
if [[ $mode == publish ]]; then
  cache_args+=(--cache-to "$cache")
  if [[ ${REQUIRE_EXISTING_CACHE:-0} == 1 ]]; then expected=reuse; fi
else
  bash "$checker" digest publish.digest >/dev/null
  if [[ $mode == changed ]]; then
    [[ -f $work/context/ci/verify.py && ! -L $work/context/ci/verify.py ]]
    printf '\nprint("%s")\n' "$marker" >> "$work/context/ci/verify.py"
  fi
fi

builder=(buildah --storage-driver vfs --root "$work/root" --runroot "$work/runroot")
consumer=(buildah --storage-driver vfs --root "$work/pull-root" --runroot "$work/pull-runroot")
images=$("${builder[@]}" images -q)
[[ -z $images ]]
printf 'Fresh storage for job %s, remote cache %s (%s)\n' "$CI_JOB_ID" "$cache" "$mode"
"${builder[@]}" bud --authfile "$REGISTRY_AUTH_FILE" --pull=always --layers --timestamp 0 \
  "${cache_args[@]}" --build-arg "BASE_IMAGE=$base_image" --tag "$image" "$work/context" 2>&1 | tee build.log
bash "$checker" log "$expected" build.log "$cache" "$marker"
bash "$checker" healthy build.log
"${builder[@]}" push --authfile "$REGISTRY_AUTH_FILE" --digestfile image.digest "$image" "docker://$image" 2>&1 | tee push.log
bash "$checker" healthy push.log
digest=$(bash "$checker" digest image.digest)
case $mode in
  publish) cp image.digest publish.digest ;;
  reuse) bash "$checker" same publish.digest image.digest ;;
  changed) bash "$checker" different publish.digest image.digest ;;
esac

# Pull by registry digest with zero local layers. Running the image also
# checks the package report when the original install RUN was cached.
"${consumer[@]}" from --pull=always --name proof --authfile "$REGISTRY_AUTH_FILE" "$image_name@$digest" 2>&1 | tee pull.log
bash "$checker" healthy pull.log
"${consumer[@]}" run proof -- python /opt/proof/verify.py 2>&1 | tee verify.log
bash "$checker" healthy verify.log
grep -qx 'ARSENAL_PROOF_OK' verify.log
if [[ $mode == changed ]]; then
  grep -qx "$marker" verify.log
elif grep -q '^ARSENAL_SOURCE_' verify.log; then
  echo 'Unexpected changed-source marker' >&2
  exit 1
fi
printf 'Verified %s@%s\n' "$image_name" "$digest"
