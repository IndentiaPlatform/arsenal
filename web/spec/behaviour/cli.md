# CLI - behaviour specification

Clean-room specification of what the artifact repository must offer on the wire so that the
vendor's command-line client (`jf`, version 2.133.0 used for probing) works against it
unchanged. The client itself is not ours. This document describes the **server-side
contract the client depends on**: which endpoints it calls, in which order, with which
headers and bodies, and which answers it needs to succeed.

Sources: the docs mirror listed in `areas/cli.txt` (command reference, generic files,
build integration, authentication, output format), plus black-box probing on
2026-11-20. For the probe, `jf` ran against the reference instance (`EP_ORIG_URL`, hosted
trial, `Artifactory/7.178.3`) through a local logging proxy, which recorded the exact
requests. Everything the probe created (one generic repository, one build) was deleted
afterwards. Requirements marked *(observed)* were confirmed on the wire. The rest come
from the docs or from the client's visible needs.

Only identifiers, paths, header names, JSON field names and status codes are quoted.

## Purpose

CI pipelines and operators use the CLI for five jobs: checking that the server is
reachable, uploading and downloading files with wildcards, searching and tagging files
with properties, copying and moving files between repositories, and recording builds
(build-info) and promoting them. Without these the product is not a drop-in replacement.
Almost every bulk command first resolves its file pattern with a server-side query (AQL)
and then acts on each match through a plain REST call. So the query endpoint is the
centre of this area.

## Terms

- `$AF` = `$EP_URL/artifactory`. The CLI is configured with `--url $EP_URL` and
  `--artifactory-url $AF/`.
- **error body**: `{"errors":[{"status":<int>,"message":"<text>"}]}` (product-wide, see
  `spec/repos.md`). The CLI prints the message, so it must be meaningful.
- **AQL**: the query language posted as plain text to `$AF/api/search/aql`. This spec
  only covers the subset the CLI emits.
- **matrix parameters**: `;key=value` segments appended to the last path segment of a
  deploy URL. They carry properties and are not part of the stored file name.
- **build-info**: a JSON record of one CI build (`name`, `number`, modules with
  artifacts and dependencies), stored by the server.

## Observed call sequences (for orientation)

| command | requests, in order *(observed)* |
|---------|----------------------------------|
| any command, config with user+password | `POST $AF/api/security/token` (form, refreshable) once, then every call uses `Authorization: Bearer` |
| `jf rt ping` | `GET $AF/api/system/ping` |
| `jf rt u <files> <repo>/<path>` | one `PUT $AF/<repo>/<path>[;props]` per file with checksum headers. Above 10 KiB the first try is a checksum deploy |
| `jf rt u --sync-deletes P` | PUTs with `;sync.deletes.timestamp=<ms>`, then 2 AQL queries, then `DELETE` of stale items |
| `jf rt s`, `dl`, `sp`, `delp`, `cp`, `mv`, `del` | `GET $AF/api/system/version` (not for cp/mv/del), `POST $AF/api/search/aql`, then per match: `GET $AF/<repo>/<path>` / `PUT` or `DELETE $AF/api/storage/...?properties=` / `POST $AF/api/copy|move/...` / `DELETE $AF/<repo>/<path>` |
| `jf rt bp <n> <nr>` | `PUT $AF/api/build` then `GET $AF/api/system/version` |
| `jf rt dl --build n/nr` | `GET $AF/api/build/<n>/<nr>`, AQL with a build criterion, then GETs |
| `jf rt bpr` | `POST $AF/api/build/promote/<n>/<nr>` |
| `jf rt bdi` | `POST $AF/api/build/retention/<n>?async=false` |

## Scope

**In (MVP)**

- Reachability and version: `api/system/ping`, `api/system/version`.
- The CLI's session token: refreshable token issue and refresh on
  `api/security/token`, and Bearer acceptance everywhere. Basic-only and
  access-token client configs also work.
- Deploy features the CLI uses: checksum headers and verification, checksum deploy,
  matrix-parameter properties, archive explode.
- AQL `items.find` with the criteria, operators, `include`, `sort`, `offset` and `limit`
  the CLI generates, including property and build criteria.
- Item properties API (set, get, delete, recursive).
- Copy and move API (including dry run), and recursive folder delete.
- Range requests for the CLI's split download.
- Build-info: publish, list, read, delete, promote.
- End-to-end runs of the real client: `jf rt ping|u|dl|s|sp|delp|cp|mv|del|bp|bpr` and
  `jf rt u --spec`, `--sync-deletes`, `--explode`, `--archive zip`, `dl --build`.

**Out (LATER or never)**

- Multi-part upload (`--min-split`, default 200 MiB, via `$AF/api/v1/uploads/...`).
- Build retention / discard (`api/build/retention`), build aggregation, `--project`
  builds (`buildRepo`/`project` params), the build-info UI link.
- AQL domains other than items (`builds.find`, `entries`, `archive.entries`), `stat.*`,
  `.transitive()`, and the native field names beyond the CLI subset.
- `jf rt transfer-files` / `transfer-config`, replication, `jf rt users-create` CSV and
  `group-create` / `permission-target-create` (the security wire contract is in
  `spec/security.md`, the client run is LATER), `jf atc` (access tokens: security area).
- Package-manager wrappers (`jf npm|mvn|pip|docker ...`): owned by the package areas.
- Scanning commands (`jf scan`, `jf audit`, `jf rt bs`): scan area.
- OIDC exchange, browser login (`jf login`), SSH and mTLS client auth.
- Usage reporting (`POST $AF/api/system/usage`, `jfconnect/...`). The CLI ignores errors
  there, so the MVP may answer `404`.

## Requirements

### Reachability and authentication

**REQ-CLI-001 [MVP]** When any caller sends `GET $AF/api/system/ping`, the system shall
answer `200` with `Content-Type: text/plain` and the body `OK`, with or without
credentials *(observed)*. `jf rt ping` prints that body and exits 0.

**REQ-CLI-002 [MVP]** When an authenticated caller sends `GET $AF/api/system/version`, the
system shall answer `200` with JSON containing `version` (a dotted numeric string),
`revision` and `addons` (array of strings) *(observed: `7.178.3`)*. The CLI gates
features on this number, so the MVP shall report a value of at least `7.0.0`. Reporting
`7.x` is recommended so that the newest client code paths are chosen.

**REQ-CLI-003 [MVP]** When a caller authenticated with Basic credentials sends
`POST $AF/api/security/token` with form fields `username=<self>`,
`scope=member-of-groups:*`, `expires_in=3600` and `refreshable=true`
(`Content-Type: application/x-www-form-urlencoded`), the system shall answer `200` with
JSON `{access_token, refresh_token, expires_in, scope, token_type:"Bearer"}`
*(observed)*. The CLI does this on its first command when it is configured with a
password. If this endpoint fails, every command fails (observed with a `404` injected
by the proxy), so the endpoint is mandatory. It extends REQ-SECURITY-040 with
`refreshable` and `refresh_token`.

**REQ-CLI-004 [MVP]** When a caller sends `POST $AF/api/security/token` with form fields
`grant_type=refresh_token`, `refresh_token=<r>` and `access_token=<a>` from a previous
answer, the system shall answer `200` with a new token pair of the same shape, without
needing Basic credentials *(observed)*. The new access token shall be accepted as Bearer.
Unknown or already used refresh tokens shall get `400` or `401` with an error body.

**REQ-CLI-005 [MVP]** When a request carries `Authorization: Bearer <access_token>` from
REQ-CLI-003/004, the system shall accept it on every endpoint in this spec with the
identity of the user who asked for it *(observed)*.

**REQ-CLI-006 [MVP]** When the CLI is configured with `--basic-auth-only`, it skips the
token step and sends Basic credentials on every call *(observed)*. The system shall serve
all endpoints in this spec under Basic auth too.

**REQ-CLI-007 [MVP]** When the CLI is configured with `--access-token <t>` (a token from
`POST /access/api/v1/tokens` or REQ-CLI-003), it sends `Authorization: Bearer <t>` with no
token exchange *(observed)*. The system shall accept it (see REQ-SECURITY-035).

### Deploy

**REQ-CLI-008 [MVP]** When a client sends `PUT $AF/<repo>/<path>` with the headers
`X-Checksum-Sha1`, `X-Checksum-Md5` and `X-Checksum` (the SHA-256) matching the body, the
system shall store the file and answer `201` with the item-created JSON of REQ-REPOS-026,
whose `checksums` equal the sent values *(observed: the CLI sends all three on every
upload)*.

**REQ-CLI-009 [MVP]** When a deploy carries an `X-Checksum-Sha1` (or `X-Checksum-Md5`,
`X-Checksum-Sha256`, `X-Checksum`) that does not match the body, the system shall answer
`409` with an error body and store nothing *(observed for SHA-1)*. The CLI then reports
the file as failed.

**REQ-CLI-010 [MVP]** When a deploy URL carries matrix parameters
(`PUT $AF/<repo>/<dir>/<file>;k1=v1;k2=v2`), the system shall store the file under
`<dir>/<file>` (without the parameters) and attach the properties `k1=[v1]`, `k2=[v2]`.
Keys and values are percent-decoded. `,` inside a value separates multiple values
*(observed; the CLI uses this for `--target-props`, file-spec `props`, and the
`build.name`, `build.number`, `build.timestamp` properties of `--build-name/--build-number`)*.

**REQ-CLI-011 [MVP]** When a deploy carries `X-Checksum-Deploy: true` and an
`X-Checksum-Sha1` (optionally `X-Checksum-Sha256`) of content the system already stores
anywhere, the system shall create the item from the stored content without reading a
body and answer `201` with item-created JSON *(observed)*.

**REQ-CLI-012 [MVP]** When a checksum deploy names a checksum the system does not hold, the
system shall answer `404` with an error body and create nothing *(observed: message
"Checksum deploy failed ...")*. The CLI then retries with a full upload. Files over
10 KiB always go through this path, so a wrong status here breaks large uploads.

**REQ-CLI-013 [MVP]** When a deploy carries `X-Explode-Archive: true` and the body is a
`zip` archive, the system shall store each archive entry under the target's parent
folder with its relative path, shall not store the archive itself, and shall answer
`200` (or `201`) *(observed: `200`, empty body)*. `tar`, `tar.gz` and `tgz` are [LATER].

### Query (AQL subset)

**REQ-CLI-014 [MVP]** When an authenticated caller sends `POST $AF/api/search/aql` with an
AQL text body and either no `Content-Type` or `text/plain`, the system shall answer
`200` with `Content-Type: application/json` and
`{"results":[...],"range":{"start_pos":<int>,"end_pos":<int>,"total":<int>,"limit":<int>}}`
*(observed; the CLI sends no content type. The original rejects
`application/x-www-form-urlencoded` with `415`, and the MVP may accept it)*.

**REQ-CLI-015 [MVP]** When an AQL query is `items.find(<criteria>)`, the system shall
return items matching all top-level criteria. It shall support:
- the fields `repo`, `path`, `name`, `type`;
- equality (`"f":"v"`), `{"$eq":v}`, `{"$ne":v}`, and `{"$match":p}` / `{"$nmatch":p}`,
  where `*` matches any run of characters (including `/` in `path`) and `?` exactly one;
- `"$and":[...]` and `"$or":[...]` with nesting.

Matching repositories that do not exist yield no results, not an error *(observed)*.

**REQ-CLI-016 [MVP]** When an AQL criteria object repeats a key (the CLI emits two
`"$or"` keys in one object, for example), the system shall apply every occurrence as a
further AND condition, not keep only the last one *(observed: `$or:[path w]` and
`$or:[path up]` together give an empty result)*.

**REQ-CLI-017 [MVP]** When a criterion is `"@<key>":"<value>"`, the system shall match
items that have property `<key>` with that value. When it is
`"@<key>":{"$ne":"<value>"}`, it shall match items that do not have that value for
`<key>`, **including items without the property** *(observed; `--sync-deletes` depends
on this)*. `$match` on property values follows REQ-CLI-015.

**REQ-CLI-018 [MVP]** When an AQL query has no `type` criterion, the system shall return
files only. `"type":"folder"` returns folders and `"type":"any"` returns both
*(observed)*. Item `path` is the parent folder relative to the repository root, with no
leading or trailing `/`. Items directly under the root have `path` `"."`, and the root
folder itself is an item with `path` `"."` and `name` `"."` *(observed)*.

**REQ-CLI-019 [MVP]** When the query ends in `.include("f1","f2",...)`, each result shall
contain exactly the requested fields of: `repo`, `name`, `path`, `type`, `size` (number),
`created`, `modified` (ISO-8601 UTC with milliseconds), `actual_md5`, `actual_sha1`,
`sha256`. When `"property"` is included, a result with properties shall carry
`"properties":[{"key":k,"value":v},...]` (one entry per value) and a result without
properties shall leave the field out *(observed)*. Without `.include`, the system shall
return at least `repo`, `path`, `name`, `type`, `size`, `created` and `modified`.

**REQ-CLI-020 [MVP]** When the query has `.sort({"$asc"|"$desc":["f",...]})`, `.offset(n)`
and/or `.limit(m)`, the system shall order by the given fields, skip `n` and return at
most `m` items. `range.start_pos` is `n`, `range.end_pos` is `n + returned`,
`range.limit` is `m`, and `range.total` is the number of returned items *(observed: with
offset 1, limit 2 and 2 matches, the answer was `start_pos` 1, `end_pos` 1, `total` 1,
`limit` 2)*. Without `.limit`, the system shall still cap the result size and report the
cap in `range.limit` *(observed: 500000)*. (`jf rt s --sort-by/--limit/--offset` uses
this.)

**REQ-CLI-021 [MVP]** When the AQL text cannot be parsed, the system shall answer `400` with
an error body *(observed: "Failed to parse query ...")*. Without credentials it shall
answer `401` *(observed)*. Results shall only contain items the caller may read (see
`spec/security.md`).

**REQ-CLI-022 [MVP]** When a criterion is `"artifact.module.build.name":"<n>"` combined with
`"artifact.module.build.number":"<nr>"`, the system shall return items that are
artifacts of that published build. Matching by checksum is allowed: the original also
returns other items with the same SHA-1 *(observed)*, and the CLI filters further by the
build-info. Used by `jf rt dl --build n/nr` and `jf rt s --build`.

### Item properties

**REQ-CLI-023 [MVP]** When a caller with annotate rights sends
`PUT $AF/api/storage/<repo>/<path>?properties=k1=v1,v2;k2=v3&recursive=0|1`, the system
shall set (replace) those keys on the item and answer `204` *(observed)*. Values are
percent-decoded (`%20` becomes a space) and `,` separates multiple values *(observed)*.
On a folder with `recursive=1` (the default), the keys shall also be set on everything
below it.

**REQ-CLI-024 [MVP]** When a caller sends `GET $AF/api/storage/<repo>/<path>?properties`
(all keys) or `?properties=k1,k2` (selected keys), the system shall answer `200` with
`{"properties":{"k":["v",...]},"uri":"$AF/api/storage/<repo>/<path>"}` *(observed)*. When
none of the asked keys exist (or the item has no properties) it shall answer `404` with
an error body *(observed)*. A missing item answers `404`.

**REQ-CLI-025 [MVP]** When a caller sends
`DELETE $AF/api/storage/<repo>/<path>?properties=k1,k2&recursive=0|1`, the system shall
remove those keys (from children too when recursive on a folder) and answer `204`
*(observed)*. Keys that are not present are ignored.

### Copy, move, delete

**REQ-CLI-026 [MVP]** When a caller sends `POST $AF/api/copy/<srcRepo>/<srcPath>?to=/<dstRepo>/<dstPath>`
for an existing file or folder, the system shall copy it (folders recursively, properties
included) and answer `200` with
`{"messages":[{"level":"INFO","message":"..."}]}` *(observed)*. The source stays.
`to` may be percent-encoded and may omit the leading `/` *(observed: the CLI sends
`to=<repo>%2F<path>`)*.

**REQ-CLI-027 [MVP]** When a caller sends `POST $AF/api/move/<srcRepo>/<srcPath>?to=...`,
the system shall behave as REQ-CLI-026 and then remove the source *(observed)*.

**REQ-CLI-028 [MVP]** When a copy or move has `dry=1`, the system shall answer as if it ran
(`200`, an `INFO` message) but change nothing *(observed)*.

**REQ-CLI-029 [MVP]** When the copy or move source does not exist, or the target
repository does not exist, the system shall answer `400` with
`{"messages":[{"level":"ERROR","message":"..."}]}` and change nothing *(observed)*.
(The docs allow `404` for a missing source. The test accepts `400` and `404`.)

**REQ-CLI-030 [MVP]** When a caller sends `DELETE $AF/<repo>/<folder>/` for a folder, the
system shall delete the folder and everything under it and answer `204` *(observed via
`--sync-deletes`)*.

### Download

**REQ-CLI-031 [MVP]** When `jf rt dl <repo>/<pattern> <dir>` runs, the system shall serve
the AQL lookup and the `GET $AF/<repo>/<path>` of each match so that the downloaded
files equal the uploaded bytes. With `--flat` the hierarchy is dropped, and without it
the repository paths are kept *(observed)*. The `X-Checksum-Sha1` / `X-Checksum-Sha256`
response headers (REQ-REPOS-026) let the client verify the download.

**REQ-CLI-032 [MVP]** When a `GET $AF/<repo>/<path>` carries `Range: bytes=a-b`, the system
shall either answer `206` with `Content-Range: bytes a-b/<size>` and exactly those bytes,
or answer `200` with the whole file. It shall send `Accept-Ranges: bytes` only if it
honours ranges. (Docs: the CLI splits downloads of files over 5 MiB into parallel range
requests when the server advertises ranges.)

### Build-info

**REQ-CLI-033 [MVP]** When a caller with deploy rights sends `PUT $AF/api/build` with a
build-info JSON body (`Content-Type: application/vnd.org.jfrog.artifactory+json`. The MVP
shall also accept `application/json`), the system shall store it and answer `204`
*(observed)*. Minimum body: `name`, `number` (string), `started` (ISO-8601 with offset,
e.g. `2026-11-20T16:38:37.445+0100`). Optional: `url`, `agent{name,version}`,
`buildAgent{name,version}`, `durationMillis`, `properties{}`, and
`modules[{id,type,artifacts[{name,type,path,sha1,md5,sha256,originalDeploymentRepo}],
dependencies[{id,type,scopes,sha1,md5,sha256}]}]`. The listed fields shall be stored and
returned. Unknown top-level fields may be dropped *(observed: the original drops them)*.
A body without `name` or `number` shall get `400` *(observed for a missing `name`)*.

**REQ-CLI-034 [MVP]** When a caller sends `GET $AF/api/build`, the system shall answer `200`
with `{"builds":[{"uri":"/<name>","lastStarted":"<iso>"}],"uri":"..."}`, one entry per
build name *(observed)*. With no builds, the docs allow `404`, and the MVP may answer
`200` with an empty list.

**REQ-CLI-035 [MVP]** When a caller sends `GET $AF/api/build/<name>`, the system shall answer
`200` with `{"buildsNumbers":[{"uri":"/<number>","started":"<iso>"}],"uri":"..."}`,
newest first *(observed)*. For an unknown name it shall answer `404` with an error body
*(observed)*.

**REQ-CLI-036 [MVP]** When a caller sends `GET $AF/api/build/<name>/<number>`, the system
shall answer `200` with `{"buildInfo":{...},"uri":"..."}`, where `buildInfo` holds the
published fields (`name`, `number`, `started`, `modules`, ...) *(observed)*. For an
unknown number it shall answer `404` with an error body *(observed)*. Names and numbers
arrive percent-encoded in the path.

**REQ-CLI-037 [MVP]** When a caller sends
`DELETE $AF/api/build/<name>?buildNumbers=<n1>,<n2>&artifacts=0|1&deleteAll=0|1`, the
system shall delete the listed numbers (or all of them with `deleteAll=1`) and answer
`200` with a short text confirmation. With `artifacts=1` it shall also delete the
artifacts the builds list. It shall answer `404` with an error body when none of the
listed numbers exist *(observed)*. (`deleteAll=1` for an unknown name answers `200` on the
original *(observed)*, and the MVP may do the same.)

**REQ-CLI-038 [MVP]** When a caller sends `POST $AF/api/build/promote/<name>/<number>` with
`Content-Type: application/vnd.org.jfrog.artifactory.build.PromotionRequest+json` (or
`application/json`) and `{status, comment, targetRepo, copy, dependencies, failFast,
dryRun, properties:{k:[v]}}`, the system shall copy (`copy:true`) or move the build's
artifacts into `targetRepo`, set `properties` on them, append
`{status, comment, repository, timestamp, user}` to `buildInfo.statuses`, and answer
`200` with `{"messages":[...]}` *(observed: `200`, empty messages, properties applied)*.
With `dryRun:true` nothing changes. An unknown build shall get `404`. A missing
`targetRepo` with `copy`/move requested shall get `400`.

### Real-client end to end

**REQ-CLI-039 [MVP]** When an operator configures the CLI with `jf config add --url $EP_URL
--artifactory-url $AF/ --user U --password-stdin` and runs `jf rt ping`, the command shall
print `OK` and exit 0 (REQ-CLI-001 + 003 + 005 together) *(observed)*.

**REQ-CLI-040 [MVP]** When `jf rt u "src/(*)" "<repo>/up/{1}" --target-props "a=1;b=2"` is
run and the files are fetched back with `jf rt dl`, every file shall arrive with the
same bytes, the properties shall be visible with `jf rt s --props a=1`, and
`jf rt s` shall print `path`, `type`, `size`, `sha1`, `sha256`, `md5`, `props` for each
match *(observed)*. A file spec (`jf rt u --spec`) with `pattern`/`target`/`props`
shall give the same result *(observed)*.

**REQ-CLI-041 [MVP]** When `jf rt sp`, `jf rt delp`, `jf rt cp`, `jf rt mv` and `jf rt del`
run on a pattern, the system shall end in the state the command describes (properties
added or removed, file copied, moved, deleted), and each command shall exit 0 with
`totals.success` equal to the number of matches *(observed)*.

**REQ-CLI-042 [MVP]** When `jf rt u ... --sync-deletes <repo>/<dir>/ --quiet` re-uploads a
smaller file set, the files no longer present locally shall be gone from `<dir>` and the
others kept *(observed; needs REQ-CLI-010, 017, 030)*.

**REQ-CLI-043 [MVP]** When `jf rt u <file> <repo>/<path> --build-name N --build-number R`,
then `jf rt bp N R`, then `jf rt dl "<repo>/*" <dir> --build N/R` run, the build shall be
readable (REQ-CLI-036) with the uploaded artifact in a module, and the download shall
fetch exactly that artifact *(observed)*.

**REQ-CLI-044 [MVP]** When `jf rt bpr N R <target> --status=S --copy=true --props k=v`
runs, the build's artifacts shall exist in `<target>` with property `k=v` *(observed)*.

**REQ-CLI-045 [MVP]** When `jf rt u <archive.zip> <repo>/<dir>/ --explode` runs, the
archive entries shall be in `<dir>/` and the archive itself shall not *(observed)*. When
`jf rt u "<files>" <repo>/<dir>/x.zip --archive zip` runs, `x.zip` shall be stored as a
normal file (client-side packing, no server feature) *(observed)*.

### LATER

**REQ-CLI-046 [LATER]** Multi-part upload for files above `--min-split` (default 200 MiB):
the `$AF/api/v1/uploads/...` protocol, with the client falling back to a single PUT when
the server lacks it.

**REQ-CLI-047 [LATER]** Build retention: `POST $AF/api/build/retention/<name>?async=false`
with `{"count":"<n>","deleteBuildArtifacts":bool,...}` answers `204`, and `count < 1`
answers `400` ("needs to be a positive number") *(observed)*. On the original, `count 1`
answered `204` but kept two builds when checked right after *(observed, unexplained)*.

**REQ-CLI-048 [LATER]** Builds in projects (`?project=` / `buildRepo=` parameters, the
`<project>-build-info` repository), build aggregation (`jf rt ba`), and build
dependencies with `dependencies:true` in promotion.

**REQ-CLI-049 [LATER]** Re-publishing an existing name/number. The CLI's `--overwrite`
deletes the old occurrences first. Without it the server keeps several occurrences
(distinguished by `started`). The MVP may simply replace.

**REQ-CLI-050 [LATER]** Explode of `tar`, `tar.gz` and `tgz` archives, and the
`symlink.dest` properties used by `--symlinks`.

**REQ-CLI-051 [LATER]** AQL beyond the CLI subset: `builds.find`, `entries`,
`archive.entries`, `stat.downloads`, `.transitive()`, `$gt/$lt/$gte/$lte` on dates and
sizes, `$last`/`$before` relative times.

**REQ-CLI-052 [LATER]** `jf rt transfer-files` / `transfer-config` (server-to-server
migration plugin protocol).

**REQ-CLI-053 [LATER]** `jf rt users-create --csv`, `group-create`, `group-add-users`,
`permission-target-create` client runs (the wire API is in `spec/security.md`).

**REQ-CLI-054 [LATER]** Refresh-token rotation policy (whether a used refresh token stays
valid) and the CLI's automatic refresh after `expires_in` (an hour is too long for a
conformance test).

## Testability

Every MVP requirement has a test in `conformance/tests/cli.sh` (`t_cli_001` ...
`t_cli_045`). These checks are weaker than the requirement:

- **REQ-CLI-006 / 007**: the test proves that the CLI works in these modes. It cannot see
  which header the CLI sent, because there is no proxy in the suite.
- **REQ-CLI-012**: the test proves that the `404` happens, and that a large `jf rt u`
  still succeeds. It cannot see the client's retry.
- **REQ-CLI-021**: the readable-items-only part needs a non-admin user. It is covered by
  the security area and not repeated here.
- **REQ-CLI-032**: accepts either valid outcome (`206` with correct bytes, or `200`
  without the `bytes` advertisement). The split download itself is checked by comparing
  a 6 MiB file fetched with `jf rt dl --split-count=3 --min-split=1024`.

## Open questions

1. The CLI depends hard on `POST $AF/api/security/token` with `refreshable=true`
   (REQ-CLI-003). Do we keep that legacy endpoint permanently, or ship docs telling users
   to configure `--basic-auth-only` / `--access-token`? I recommend keeping it.
2. Checksum deploy (REQ-CLI-011) lets anyone who knows a SHA-1 copy content they may not
   be able to read. Should the MVP limit the lookup to repositories the caller can read?
   I recommend that, since it is invisible to honest clients.
3. The AQL build criterion matches by checksum on the original (REQ-CLI-022). Is exact
   artifact membership acceptable, given that the CLI filters anyway?
4. `range.total` on the original is the size of the returned page, not the full match
   count (REQ-CLI-020). Copy that, or report the true total? Report the true total only
   if no client depends on the original's value.
5. Should `POST $AF/api/system/usage` be accepted and dropped (`200`) to keep CLI debug
   logs clean, or left at `404`?
6. `jf rt bce` sends the whole process environment (minus `*password*`, `*secret*`,
   `*key*`, `*token*`, `*auth*` names) into build-info. Should the server offer a
   redaction filter? That is out of scope for the MVP, but it is a data-leak path for
   pipelines.
