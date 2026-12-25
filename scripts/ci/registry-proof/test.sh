#!/usr/bin/env bash
set -euo pipefail

check="$(cd "$(dirname "$0")" && pwd)/check.sh"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
negative=0
reject() {
  if bash "$check" "$@" >/dev/null 2>&1; then
    printf 'Unexpected acceptance: %s\n' "$*" >&2
    exit 1
  fi
  negative=$((negative + 1))
}

base=registry.example.org:5443/build-cache/app
repo=$(CI_PIPELINE_ID=111 bash "$check" repo "$base" 12 main)
[[ $repo == "$(CI_PIPELINE_ID=222 bash "$check" repo "$base" 12 main)" ]]
[[ $repo != "$(bash "$check" repo "$base" 13 main)" ]]
[[ $repo != "$(bash "$check" repo "$base" 12 other)" ]]
reject repo "$base" 12 '../main'

printf -v key '%064d' 1
printf -v layer '%064d' 2
install='STEP 4/8: RUN update-ca-certificates && python -m pip install -r /opt/proof/requirements.txt'
remote="--> Cache pulled from remote $repo:$key:$key"
used="--> Using cache $layer"
later='STEP 5/8: ENV PYTHONPATH=/opt/proof/packages'
marker=ARSENAL_SOURCE_123
printf '%s\n' "$install" "--> Pushing cache [$repo]:$key" > cold.log
printf '%s\n' "$install" "$remote" "$used" "$later" > warm.log
printf '%s\n' "$install" "$remote" "$used" "$later" \
  'STEP 6/8: COPY ci/verify.py /opt/proof/' \
  'STEP 7/8: RUN python /opt/proof/verify.py' 'ARSENAL_PROOF_OK' "$marker" \
  'STEP 8/8: CMD ["python", "/opt/proof/verify.py"]' > changed.log
bash "$check" log publish cold.log "$repo"
bash "$check" log publish warm.log "$repo"
bash "$check" log reuse warm.log "$repo"
bash "$check" log changed changed.log "$repo" "$marker"
bash "$check" healthy warm.log

# The old awk accepted this: an executed RUN followed by an unrelated cache hit.
printf '%s\n' "$install" 'ARSENAL_PROOF_OK' "$later" "$remote" "$used" > wrong-step.log
reject log reuse wrong-step.log "$repo"
printf '%s\n' "$install" "$remote" "$later" "$used" > split.log
reject log reuse split.log "$repo"
printf '%s\n' "$install" "$used" > local.log
reject log reuse local.log "$repo"
printf '%s\n' "$install" "$remote" > remote-only.log
reject log reuse remote-only.log "$repo"
printf '%s\n' "$install" "$remote" "$used" "$install" > duplicate.log
reject log reuse duplicate.log "$repo"
reject log reuse warm.log "$repo-other"
reject log reuse cold.log "$repo"
reject log changed changed.log "$repo" ARSENAL_SOURCE_OTHER
sed '/^STEP 6/a\
--> Using cache stale
' changed.log > stale.log
reject log changed stale.log "$repo" "$marker"
printf '%s\n' 'Failed, retrying in 1s ... received unexpected HTTP status: 503 Service Unavailable' > retry.log
reject healthy retry.log
for response in 'HTTP 503' 'HTTP/1.1 500' 'HTTP/2 504' 'Status Code: 502' \
                'status=503' '503 Service Unavailable' 'Failed, retrying in 1s'; do
  printf '%s\n' "$response" 'Pushed successfully' > retry.log
  reject healthy retry.log
done
printf '%s\n' 'HTTP/2 201' 'Downloaded 503 bytes' 'registry.example.org:5000' > success.log
bash "$check" healthy success.log

printf 'sha256:%s' "$key" > publish.digest
printf 'sha256:%s\n' "$key" > reuse.digest
printf 'sha256:%s\n' "$layer" > changed.digest
bash "$check" same publish.digest reuse.digest
bash "$check" different publish.digest changed.digest
reject same publish.digest changed.digest
reject different publish.digest reuse.digest
printf 'sha256:bad\n' > invalid.digest
reject different publish.digest invalid.digest
cat reuse.digest changed.digest > multiple.digest
reject digest multiple.digest
: > empty.digest
reject digest empty.digest
printf 'Registry proof checks passed (%s negative controls)\n' "$negative"
