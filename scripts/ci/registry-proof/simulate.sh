#!/usr/bin/env bash
# Offline orchestration test. The fake CLI checks the arguments, observes
# changed source in the copied context and requires a separate pull store.
set -euo pipefail
runner="$(cd "$(dirname "$0")" && pwd)/build.sh"
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
cd "$dir"
mkdir -p bin context/ci
printf 'print("ARSENAL_PROOF_OK")\n' > context/ci/verify.py
printf '{}\n' > auth.json
cat > bin/buildah <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
[[ $1 == --storage-driver && $2 == vfs && $3 == --root && $5 == --runroot ]]
root=$4
action=$7
shift 7
if [[ $action == images ]]; then
  [[ ! -e $root ]]
  exit
fi
printf -v key '%064d' 1
printf -v layer '%064d' 2
case "$action" in
  bud)
    [[ $1 == --authfile && $2 == "$REGISTRY_AUTH_FILE" && $3 == --pull=always ]]
    [[ $4 == --layers && $5 == --timestamp && $6 == 0 && $7 == --cache-from ]]
    [[ $8 == "registry.example.org/cache/app/project-12/main" ]]
    [[ -f ${!#}/ci/verify.py ]]
    printf '%s\n' "$root" > builder-root
    echo 'STEP 2/5: RUN update-ca-certificates && python -m pip install -r /opt/proof/requirements.txt'
    if [[ $9 == --cache-to && $CI_PIPELINE_ID == 111 ]]; then
      [[ $8 == "${10}" ]]
      echo "--> Pushing cache [$8]:$key"
    else
      echo "--> Cache pulled from remote $8:$key:$key"
      echo "--> Using cache $layer"
    fi
    echo 'STEP 3/5: COPY ci/verify.py /opt/proof/'
    echo 'STEP 4/5: RUN python /opt/proof/verify.py'
    sed -n 's/^print("\(.*\)")$/\1/p' "${!#}/ci/verify.py" | tee runtime
    ;;
  push)
    [[ $1 == --authfile && $2 == "$REGISTRY_AUTH_FILE" && $3 == --digestfile && $6 == "docker://$5" ]]
    if grep -q '^ARSENAL_SOURCE_' runtime; then key=$layer; fi
    echo "sha256:$key" > "$4"
    echo "Pushed $5"
    ;;
  from)
    [[ $root != "$(cat builder-root)" && $1 == --pull=always && $2 == --name && $3 == proof ]]
    [[ $4 == --authfile && $5 == "$REGISTRY_AUTH_FILE" && $6 == "registry.example.org/hosted/app@$(cat image.digest)" ]]
    echo "Pulled $6"
    ;;
  run)
    [[ $1 == proof && $2 == -- && $3 == python && $4 == /opt/proof/verify.py ]]
    cat runtime
    ;;
  *) exit 1 ;;
esac
STUB
chmod +x bin/buildah
export PATH="$dir/bin:$PATH" REGISTRY_AUTH_FILE="$dir/auth.json"
export CI_PROJECT_ID=12 CI_COMMIT_REF_SLUG=main
args=(context registry.example.org/proxy/python:3 registry.example.org/hosted/app registry.example.org/cache/app)
export CI_PIPELINE_ID=111 CI_JOB_ID=101
if REQUIRE_EXISTING_CACHE=1 bash "$runner" publish "${args[@]}" >/dev/null 2>&1; then
  echo 'Cold publish unexpectedly passed strict cross-pipeline mode' >&2
  exit 1
fi
bash "$runner" publish "${args[@]}" > seed.out
CI_JOB_ID=102 bash "$runner" reuse "${args[@]}" > reuse.out
CI_JOB_ID=103 bash "$runner" changed "${args[@]}" > changed.out
grep -qx 'ARSENAL_SOURCE_111_103' verify.log
[[ $(wc -l < context/ci/verify.py) -eq 1 ]]
CI_PIPELINE_ID=222 CI_JOB_ID=201 REQUIRE_EXISTING_CACHE=1 bash "$runner" publish "${args[@]}" > warm.out
grep -q 'reused the expected remote cache' warm.out
echo 'Simulated cold, unchanged, changed and warm cross-pipeline jobs passed'
