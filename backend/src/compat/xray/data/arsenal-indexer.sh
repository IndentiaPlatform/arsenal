#!/bin/sh
# arsenal-indexer: a clean-room stand-in for the Xray indexer that `jf scan`
# and `jf docker scan` download from GET /xray/api/v1/indexer-resources/download/<os>/<arch>
# (plan task 10.2). It speaks the same command line:
#
#   indexer-app version                        -> "jfrog xray indexer-app version <v>"
#   indexer-app graph <file> --temp-dir <dir>  -> one graph node (JSON) on stdout
#
# Exit 0 = the graph is on stdout, 3 = the file is not a supported package
# (the CLI skips it), anything else = failure (stderr is shown).
#
# It needs POSIX sh, tar, awk, sed, od and a SHA tool (sha256sum/shasum/openssl);
# unzip is used for jars when present. Supported inputs: npm tarballs, Python
# wheels, Maven jars, and docker-archive / oci-archive image tarballs (Alpine
# and Debian/Ubuntu OS packages read from the layers).
set -u

VERSION='@XRAY_VERSION@'
UNSUPPORTED=3

die() { printf 'arsenal-indexer: %s\n' "$*" >&2; exit 1; }
skip() { printf 'arsenal-indexer: %s\n' "$*" >&2; exit "$UNSUPPORTED"; }

# --- hashing ---------------------------------------------------------------
_digest() { # ALGO FILE (ALGO = 256|1|md5)
  case "$1" in
    256) for t in sha256sum 'shasum -a 256' 'openssl dgst -sha256 -r'; do
           set -- "$1" "$2" "$t"; command -v "${3%% *}" >/dev/null 2>&1 && { $3 "$2" | awk '{print $1}'; return; }
         done ;;
    1)   for t in sha1sum 'shasum -a 1' 'openssl dgst -sha1 -r'; do
           set -- "$1" "$2" "$t"; command -v "${3%% *}" >/dev/null 2>&1 && { $3 "$2" | awk '{print $1}'; return; }
         done ;;
    md5) for t in md5sum 'md5 -q' 'openssl dgst -md5 -r'; do
           set -- "$1" "$2" "$t"; command -v "${3%% *}" >/dev/null 2>&1 && { $3 "$2" | awk '{print $1}'; return; }
         done ;;
  esac
}

# --- JSON ------------------------------------------------------------------
# jstr STRING: STRING as a JSON string literal
jstr() {
  printf '%s' "$1" | awk 'BEGIN { ORS = "" }
    { if (NR > 1) s = s "\n"; s = s $0 }
    END {
      gsub(/\\/, "\\\\", s); gsub(/"/, "\\\"", s); gsub(/\t/, "\\t", s)
      gsub(/\r/, "\\r", s); gsub(/\n/, "\\n", s)
      print "\"" s "\""
    }'
}

# jlist "a b c": a JSON array of strings (newline-separated input)
jlist() {
  first=1; printf '['
  printf '%s\n' "$1" | while IFS= read -r v; do
    [ -n "$v" ] || continue
    [ "$first" = 1 ] || printf ','
    first=0; jstr "$v"
  done
  printf ']'
}

# json_top FILE KEY: the string value of top-level KEY of the JSON object in FILE
# (a top-level {"type":..} licence object gives its "type")
json_top() {
  awk -v want="$2" 'BEGIN { RS = "\001" } {
    s = $0; n = length(s); depth = 0; i = 1; key = ""; expect = 0
    while (i <= n) {
      c = substr(s, i, 1)
      if (c == "\"") {
        j = i + 1; v = ""
        while (j <= n) {
          d = substr(s, j, 1)
          if (d == "\\") { v = v substr(s, j, 2); j += 2; continue }
          if (d == "\"") break
          v = v d; j++
        }
        i = j + 1
        if (expect && (depth == 1 || (depth == 2 && inner))) {
          if (key == want || (inner && key == "type")) { print v; exit }
          expect = 0; continue
        }
        k = i; while (substr(s, k, 1) ~ /[ \t\r\n]/) k++
        if (substr(s, k, 1) == ":") { key = v; if (depth == 1) inner = 0; expect = 1; i = k + 1; continue }
        expect = 0; continue
      }
      if (c == "{" || c == "[") {
        if (c == "{" && depth == 1 && expect && key == want) inner = 1
        depth++; expect = 0
      } else if (c == "}" || c == "]") { depth--; if (depth == 1) inner = 0; expect = 0 }
      else if (c == ",") { expect = 0 }
      i++
    }
  }' "$1"
}

# flat FILE: FILE on one line without whitespace (for manifests)
flat() { tr -d ' \t\r\n' <"$1"; }

# --- package kinds ---------------------------------------------------------
emit() { # ID SHA256 SHA1 MD5 PATH LICENSES PROPS NODES
  printf '{"component_id":%s,"sha256":%s,"sha1":%s,"md5":%s,"path":%s,"licenses":%s,"properties":{%s},"nodes":[%s]}\n' \
    "$(jstr "$1")" "$(jstr "$2")" "$(jstr "$3")" "$(jstr "$4")" "$(jstr "$5")" "$(jlist "$6")" "$7" "$8"
}

emit_file() { # ID LICENSES [PROPS] [NODES]
  emit "$1" "$(_digest 256 "$FILE")" "$(_digest 1 "$FILE")" "$(_digest md5 "$FILE")" \
    "$FILE" "$2" "${3:-}" "${4:-}"
}

index_npm() {
  tar -xzf "$FILE" -C "$WORK" package/package.json 2>/dev/null \
    || tar -xzf "$FILE" -C "$WORK" ./package/package.json 2>/dev/null || return 1
  pj="$WORK/package/package.json"
  [ -f "$pj" ] || return 1
  name=$(json_top "$pj" name); version=$(json_top "$pj" version)
  [ -n "$name" ] && [ -n "$version" ] || return 1
  emit_file "npm://$name:$version" "$(json_top "$pj" license)"
}

index_wheel() {
  base=$(basename "$FILE" .whl)
  name=$(printf '%s' "$base" | cut -d- -f1); version=$(printf '%s' "$base" | cut -d- -f2)
  [ -n "$name" ] && [ -n "$version" ] && [ "$name" != "$base" ] || return 1
  name=$(printf '%s' "$name" | tr 'A-Z_.' 'a-z--')
  emit_file "pypi://$name:$version" ""
}

index_jar() {
  g=""; a=""; v=""
  if command -v unzip >/dev/null 2>&1; then
    props=$(unzip -Z1 "$FILE" 2>/dev/null | grep '^META-INF/maven/.*/pom.properties$' | head -n 1)
    if [ -n "$props" ]; then
      unzip -p "$FILE" "$props" >"$WORK/pom.properties" 2>/dev/null
      g=$(sed -n 's/^groupId=//p' "$WORK/pom.properties" | tr -d '\r')
      a=$(sed -n 's/^artifactId=//p' "$WORK/pom.properties" | tr -d '\r')
      v=$(sed -n 's/^version=//p' "$WORK/pom.properties" | tr -d '\r')
    fi
  fi
  if [ -z "$a" ] || [ -z "$v" ]; then
    base=$(basename "$FILE" .jar)
    v=$(printf '%s' "$base" | sed -n 's/^.*-\([0-9][^-]*\(-[A-Za-z0-9.]*\)\{0,1\}\)$/\1/p')
    [ -n "$v" ] || return 1
    a=${base%-"$v"}
  fi
  emit_file "gav://$g:$a:$v" ""
}

# --- images ----------------------------------------------------------------
# layer_files LAYER: pull the OS package databases out of one layer (later layers win)
layer_files() {
  for f in etc/os-release usr/lib/os-release lib/apk/db/installed var/lib/dpkg/status; do
    tar -xf "$1" -C "$ROOTFS" "$f" 2>/dev/null || tar -xf "$1" -C "$ROOTFS" "./$f" 2>/dev/null || true
  done
}

os_field() { # KEY: a field of the image's os-release
  for f in "$ROOTFS/etc/os-release" "$ROOTFS/usr/lib/os-release"; do
    [ -f "$f" ] || continue
    sed -n "s/^$1=//p" "$f" | head -n 1 | tr -d '"'"'"
    return
  done
}

# os_nodes: the graph nodes of the OS packages found in $ROOTFS
os_nodes() {
  id=$(os_field ID)
  if [ -f "$ROOTFS/lib/apk/db/installed" ]; then
    rel=$(os_field VERSION_ID | cut -d. -f1-2)
    awk -v rel="$rel" '
      function out() { if (p != "" && v != "") { printf "%s{\"component_id\":\"alpine://%s:%s:%s\"%s}", sep, rel, p, v, (l == "" ? "" : ",\"licenses\":[\"" l "\"]"); sep = "," } p = v = l = "" }
      /^P:/ { p = substr($0, 3) } /^V:/ { v = substr($0, 3) } /^L:/ { l = substr($0, 3); gsub(/["\\]/, "", l) }
      /^$/ { out() } END { out() }' "$ROOTFS/lib/apk/db/installed"
  elif [ -f "$ROOTFS/var/lib/dpkg/status" ]; then
    rel=$(os_field VERSION_CODENAME)
    [ -n "$rel" ] || rel=$(os_field VERSION_ID)
    scheme=debian; [ "$id" = ubuntu ] && scheme=ubuntu
    awk -v rel="$rel" -v scheme="$scheme" '
      function out() { if (p != "" && v != "" && ok) { printf "%s{\"component_id\":\"%s://%s:%s:%s\"}", sep, scheme, rel, p, v; sep = "," } p = v = ""; ok = 0 }
      /^Package: / { p = $2 } /^Version: / { v = $2 } /^Status: .* installed$/ { ok = 1 }
      /^$/ { out() } END { out() }' "$ROOTFS/var/lib/dpkg/status"
  fi
}

# blob DIGEST: the path of an OCI blob
blob() { printf '%s/blobs/%s/%s' "$IMG" "${1%%:*}" "${1#*:}"; }

index_image() {
  IMG="$WORK/image"; ROOTFS="$WORK/rootfs"
  mkdir -p "$IMG" "$ROOTFS"
  tar -xf "$FILE" -C "$IMG" 2>/dev/null || return 1
  if [ -f "$IMG/manifest.json" ]; then
    kind=docker
    m=$(flat "$IMG/manifest.json")
    tag=$(printf '%s' "$m" | sed -n 's/.*"RepoTags":\["\([^"]*\)".*/\1/p')
    config=$(printf '%s' "$m" | sed -n 's/.*"Config":"\([^"]*\)".*/\1/p')
    layers=$(printf '%s' "$m" | sed -n 's/.*"Layers":\[\([^]]*\)\].*/\1/p' | tr ',' '\n' | tr -d '"')
    sha=$(basename "$config" .json); sha=${sha#sha256:}
    for l in $layers; do layer_files "$IMG/$l"; done
  elif [ -f "$IMG/index.json" ]; then
    kind=oci
    idx=$(flat "$IMG/index.json")
    tag=$(printf '%s' "$idx" | sed -n 's/.*"org.opencontainers.image.ref.name":"\([^"]*\)".*/\1/p')
    mdig=$(printf '%s' "$idx" | sed -n 's/^[^]]*"manifests":\[{[^}]*"digest":"\([^"]*\)".*/\1/p')
    [ -n "$mdig" ] && [ -f "$(blob "$mdig")" ] || return 1
    man=$(flat "$(blob "$mdig")")
    config=$(printf '%s' "$man" | sed -n 's/.*"config":{[^}]*"digest":"\([^"]*\)".*/\1/p')
    sha=${config#sha256:}
    layers=$(printf '%s' "$man" | sed -n 's/.*"layers":\[\([^]]*\)\].*/\1/p' \
      | grep -o '"digest":"[^"]*"' | sed 's/"digest":"\(.*\)"/\1/')
    for l in $layers; do layer_files "$(blob "$l")"; done
  else
    return 1
  fi
  [ -n "$tag" ] || tag="$(basename "$FILE" .tar):latest"
  case "$tag" in *:*) ;; *) tag="$tag:latest" ;; esac
  emit "docker://$tag" "$sha" "" "" "$FILE" "" \
    "\"package_type\":$(jstr "$kind")" "$(os_nodes)"
}

# --- main ------------------------------------------------------------------
case "${1:-}" in
  version) printf 'jfrog xray indexer-app version %s\n' "$VERSION"; exit 0 ;;
  graph) shift ;;
  *) die "usage: indexer-app version | indexer-app graph <file> --temp-dir <dir>" ;;
esac

FILE=""; TMP=""
while [ $# -gt 0 ]; do
  case "$1" in
    --temp-dir) TMP="${2:-}"; shift 2 ;;
    --temp-dir=*) TMP="${1#*=}"; shift ;;
    --*) shift ;;
    *) [ -z "$FILE" ] && FILE="$1"; shift ;;
  esac
done
[ -n "$FILE" ] || die "no file to index"
[ -f "$FILE" ] || die "no such file: $FILE"
[ -n "$TMP" ] || TMP="${TMPDIR:-/tmp}"
mkdir -p "$TMP" || die "cannot create $TMP"
WORK=$(mktemp -d "$TMP/arsenal-indexer.XXXXXX") || die "cannot create a work directory in $TMP"
trap 'rm -rf "$WORK"' EXIT

case "$FILE" in
  *.tgz|*.tar.gz) index_npm || skip "not an npm package: $FILE" ;;
  *.whl) index_wheel || skip "not a wheel: $FILE" ;;
  *.jar|*.war|*.ear) index_jar || skip "not a maven archive: $FILE" ;;
  *.tar) index_image || skip "not a docker-archive or oci-archive image: $FILE" ;;
  *) skip "unsupported file type: $FILE" ;;
esac
