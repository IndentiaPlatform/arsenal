#!/usr/bin/env bash
# Regenerates cwe.json.gz, the CWE names and descriptions behind the graph scan's `cwe_details`
# (REQ-XRAY-DATA-071), from MITRE's CWE list, research view 1000
# (https://cwe.mitre.org/data/csv/1000.csv.zip; terms of use and attribution in
# THIRD_PARTY_NOTICES). Usage: gen-cwe.sh <workdir>  (needs curl, unzip, python3, gzip)
set -euo pipefail
out="$(cd "$(dirname "$0")" && pwd)/cwe.json.gz"
w="${1:?workdir}"; mkdir -p "$w"
curl -fsS -o "$w/1000.csv.zip" https://cwe.mitre.org/data/csv/1000.csv.zip
unzip -o -q "$w/1000.csv.zip" -d "$w"
python3 -I - "$w/1000.csv" <<'PY' | gzip -9n >"$out"
import csv, json, sys
rows = []
with open(sys.argv[1], newline="", encoding="utf-8") as f:
    for r in csv.DictReader(f):
        if r.get("Status") == "Deprecated":
            continue
        rows.append({"id": "CWE-" + r["CWE-ID"], "name": r["Name"].strip(),
                     "description": r["Description"].strip()})
rows.sort(key=lambda r: int(r["id"][4:]))
sys.stdout.write(json.dumps(rows, separators=(",", ":"), ensure_ascii=False))
PY
echo "wrote $out"
