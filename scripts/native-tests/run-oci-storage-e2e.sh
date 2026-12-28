#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
compose=(docker compose -f docker-compose.oci-storage-e2e.yml)

export STORAGE_BACKEND=${STORAGE_BACKEND:-s3}
export REGISTRY_URL=${REGISTRY_URL:-localhost:18091}

if [[ "$STORAGE_BACKEND" == s3 ]]; then
    export S3_ACCESS_KEY_ID S3_SECRET_ACCESS_KEY
    S3_ACCESS_KEY_ID="GK$(openssl rand -hex 12)"
    S3_SECRET_ACCESS_KEY=$(openssl rand -hex 32)

    "${compose[@]}" up -d --wait --wait-timeout 60 garage
    garage=("${compose[@]}" exec -T garage /garage)
    node=$("${garage[@]}" node id -q)
    "${garage[@]}" layout assign "${node%%@*}" --zone test --capacity 1G
    "${garage[@]}" layout apply --version 1
    "${garage[@]}" bucket create arsenal-oci-e2e
    "${garage[@]}" key import --yes "$S3_ACCESS_KEY_ID" "$S3_SECRET_ACCESS_KEY" >/dev/null
    "${garage[@]}" bucket allow arsenal-oci-e2e --key "$S3_ACCESS_KEY_ID" --read --write
elif [[ "$STORAGE_BACKEND" != filesystem ]]; then
    echo "Expected STORAGE_BACKEND to be s3 or filesystem" >&2
    exit 1
fi

"${compose[@]}" up -d --no-build --wait --wait-timeout 180 backend
bash scripts/native-tests/test-docker.sh

if [[ "$STORAGE_BACKEND" == s3 ]]; then
    # Check the object store itself, in addition to the OCI push/pull result.
    objects=$("${compose[@]}" exec -T backend curl -fsS \
        --aws-sigv4 'aws:amz:garage:s3' --user "$S3_ACCESS_KEY_ID:$S3_SECRET_ACCESS_KEY" \
        'http://garage:3900/arsenal-oci-e2e?list-type=2&prefix=oci-blobs%2F')
    largest=$(printf '%s' "$objects" | python3 -c '
import sys
import xml.etree.ElementTree as ET

root = ET.parse(sys.stdin).getroot()
print(max((int(node.text) for node in root.findall(".//{*}Contents/{*}Size")), default=0))
')
    if (( largest <= 5 * 1024 * 1024 )); then
        echo "No OCI blob above 5 MiB reached the Garage bucket" >&2
        exit 1
    fi
    printf 'Largest OCI blob in Garage: %s bytes\n' "$largest"
fi
