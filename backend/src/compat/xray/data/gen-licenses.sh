#!/usr/bin/env bash
# Regenerates licenses.json.gz, the Xray licence catalogue (`GET /xray/api/v1/licensesNames`),
# from the ScanCode LicenseDB (https://scancode-licensedb.aboutcode.org, CC-BY-4.0; attribution in
# THIRD_PARTY_NOTICES). Usage: gen-licenses.sh <workdir>  (needs curl, jq, gzip, xargs)
set -euo pipefail
out="$(cd "$(dirname "$0")" && pwd)/licenses.json.gz"
w="${1:?workdir}"; mkdir -p "$w/j"
base=https://scancode-licensedb.aboutcode.org
curl -fsS -o "$w/index.json" "$base/index.json"
jq -r '.[]|select(.is_deprecated|not)|.json' "$w/index.json" \
  | (cd "$w/j" && xargs -P 16 -I{} curl -fsS -m 30 -o {} "$base/{}")
jq -s '
  map({
    name: (if (.spdx_license_key // "") == "" or (.spdx_license_key|startswith("LicenseRef-"))
           then .key else .spdx_license_key end),
    full_name: .name,
    category: .category,
    references: ([.homepage_url, .osi_url] + (.text_urls // []) | map(select(. != null and . != "")) | unique | .[:3])
  })
  | unique_by(.name | ascii_downcase)
  | sort_by(.name | ascii_downcase)' "$w"/j/*.json | jq -c . | gzip -9n >"$out"
echo "wrote $out"
