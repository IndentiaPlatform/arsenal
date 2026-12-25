#!/usr/bin/env bash
# Exercise the exact job contract without a network, registry or container daemon.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/registry-build.sh"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
mkdir bin ci
git init -q
printf 'FROM scratch\n' > ci/Dockerfile
git add ci/Dockerfile
git -c user.email=fixture@example.org -c user.name=fixture commit -qm fixture
printf 'should not be in the context\n' > untracked

cat > bin/buildah <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
verb=$1
shift
[[ $1 == --authfile && $2 == */auth.json ]]
auth=$2
shift 2
echo "$verb" >> "$TRACE"
case "$verb" in
  login)
    [[ $1 == --username && $2 == fixture && $3 == --password-stdin && $4 == registry.example.org ]]
    [[ $(cat) == dummy ]]
    touch "$auth"
    ;;
  bud)
    [[ -e $auth && -z ${ARSENAL_BUILD_TOKEN:-} && $1 == --pull=always && $2 == --file && -f $3 ]]
    [[ $4 == --tag && $5 == "registry.example.org/docker/team/demo:$CI_COMMIT_SHA" && -d $6 ]]
    [[ ! -e $6/.git && ! -e $6/untracked && ! -e $6/auth.json ]]
    ;;
  push)
    [[ -e $auth && $1 == --digestfile && $4 == "docker://$3" ]]
    printf '%s\n' "$RESULT" > "$2"
    ;;
  *) exit 1 ;;
esac
STUB
chmod +x bin/buildah
export PATH="$work/bin:$PATH" TRACE="$work/trace"
export CI_PIPELINE_SOURCE=api CI_COMMIT_BRANCH=main CI_COMMIT_REF_PROTECTED=true
CI_COMMIT_SHA=$(git rev-parse HEAD)
export CI_COMMIT_SHA ARSENAL_COMMIT="$CI_COMMIT_SHA"
export ARSENAL_PLAN=demo ARSENAL_ALLOWED_PLAN=demo ARSENAL_ALLOWED_BRANCH=main
export ARSENAL_IMAGE=docker/team/demo ARSENAL_ALLOWED_IMAGE=docker/team/demo
export ARSENAL_DOCKERFILE=ci/Dockerfile ARSENAL_ALLOWED_DOCKERFILE=ci/Dockerfile
export ARSENAL_REGISTRY=registry.example.org ARSENAL_BUILD_USER=fixture ARSENAL_BUILD_TOKEN=dummy
printf -v RESULT 'sha256:%064d' 1
export RESULT
for bad in CI_PIPELINE_SOURCE=push CI_COMMIT_REF_PROTECTED=false CI_COMMIT_BRANCH=other ARSENAL_IMAGE=docker/elsewhere ARSENAL_COMMIT=stale ARSENAL_DOCKERFILE=other; do
  if env "$bad" bash "$script" > /dev/null 2>&1; then echo "accepted $bad" >&2; exit 1; fi
  [[ ! -f $TRACE ]]
done
if RESULT=invalid bash "$script" > /dev/null 2>&1; then echo 'accepted bad digest' >&2; exit 1; fi
[[ ! -e image.digest ]]
: > "$TRACE"
bash "$script"
[[ $(cat image.digest) == "$RESULT" && $(cat "$TRACE") == $'login\nbud\npush' ]]
echo "Registry build contract passed"
