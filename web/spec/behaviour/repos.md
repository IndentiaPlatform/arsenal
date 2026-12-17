# Repositories - behaviour specification

Clean-room specification of how the original artifact repository manages repositories
(local, remote and virtual) and serves generic content from them. Written from the public
documentation mirror (`areas/repos.txt`) and from black-box probing of the reference
instance. Everything here is in our own words; only identifiers, paths, header names, JSON
field names and status codes are quoted.

## Evidence and confidence

- The reference instance at `EP_ORIG_URL` is a hosted trial (`X-JFrog-Version:
  Artifactory/7.178.3`). Unlike the self-managed installs probed for other areas it
  **is fully functional**: local, remote and virtual repositories could be created, filled,
  read and deleted. All probe repositories were deleted afterwards.
- `GET /artifactory/api/system/licenses` on this hosted instance answers `400` ("does not
  require license"), so `conformance/check-original.sh` will currently record
  `original.SKIPPED` even though the target works (see Open questions).
- Requirements marked *(observed)* were confirmed on the wire. Where the docs and the wire
  disagree, the requirement says which one the MVP follows and the test accepts both.
- Package-specific behaviour (npm, Maven, PyPI, OCI) is owned by those areas; caching policy
  details of remote repositories (metadata TTLs, upstream credentials per registry, cache
  hits) are owned by the `proxy` area. This area covers the repository lifecycle and the
  package-neutral ("generic") content path that every other area builds on.

## Purpose

Give administrators one REST API to create, inspect, change, list and delete repositories,
and give every client one URL scheme, `$EP_URL/artifactory/<repoKey>/<path>`, to deploy,
download and delete files, with three repository classes:

- **local** - stores what is deployed to it;
- **remote** - fetches from an upstream URL on demand and keeps a copy in a cache
  repository named `<repoKey>-cache`;
- **virtual** - one URL over an ordered list of local, remote and other virtual
  repositories, with an optional default target for deploys.

## Terms

- `$AF` = `$EP_URL/artifactory`. Admin API root = `$AF/api`.
- **repo key** - the unique name of a repository; it is the first path segment of every
  content URL.
- **config** - the JSON document describing a repository (`key`, `rclass`, `packageType`,
  plus class-specific fields).
- **error body** - `{"errors":[{"status":<int>,"message":"<text>"}]}`, the product-wide
  error shape *(observed)*.

## Scope

**In (MVP)**

- Single-repository CRUD: `PUT|GET|POST|DELETE $AF/api/repositories/<key>`.
- Listing with `type` / `packageType` filters and `limit` / `offset` pagination, and the
  admin "all configurations" listing.
- Key validation, class/type immutability, partial updates, unknown-field tolerance.
- Remote basics: mandatory valid `url`, `-cache` companion repository, `offline` switch,
  write-only upstream password.
- Virtual basics: ordered resolution, nesting, `defaultDeploymentRepo`, package-type
  matching of members, automatic removal of deleted members.
- Include/exclude patterns and the `blackedOut` switch on any repository.
- Generic content: deploy (`PUT`), download (`GET`), delete (`DELETE`) and file info
  (`GET $AF/api/storage/<repo>/<path>`), with checksum headers.
- Auth: Basic and bearer on every call; admin-only management API.
- Clients: `curl`, and `jf rt repo-create|repo-update|repo-delete`.

**Out (LATER or never)**

- Batch endpoints under `$AF/api/v2/repositories/batch` (GET/PUT/POST/DELETE).
- `GET $AF/api/v2/repositories/<key>` (package-filtered config) and
  `GET $AF/api/repositories/existence`.
- Projects (`projectKey`, `environments`, shared and project-scoped remotes,
  `upstreamRepoKey`), federated repositories, smart remotes (`contentSynchronisation`),
  replication, release-bundle repositories.
- `priorityResolution`, repository layouts beyond storing `repoLayoutRef`, property sets,
  archive browsing, download/CDN redirect, signed URLs, scanning flags (`xrayIndex`).
- Remote cache policies (`retrievalCachePeriodSecs`, `missedRetrievalCachePeriodSecs`,
  `assumedOfflinePeriodSecs`, `hardFail`, cleanup) and cache zapping: owned by `proxy`.
- Package-specific config fields and behaviour: owned by the package areas.
- Configuration through a YAML/XML system file and the UI (see `spec/ui.md`).
- Partial-deletion reports (`202`, `207`) and worker vetoes on delete.

## Common wire conventions

- All management calls need an **admin** identity. Anonymous calls answer `401` with
  `WWW-Authenticate: Basic realm="..."`; wrong credentials answer `401` *(observed)*.
- Request bodies for create/update must be sent with `Content-Type: application/json` (the
  class-specific vendor types
  `application/vnd.org.jfrog.artifactory.repositories.<Class>RepositoryConfiguration+json`
  are also accepted). Any other content type answers `415` *(observed)*.
- Create and update answer `200` with a short `text/plain` confirmation, not JSON
  *(observed)*. Clients must not parse it; the MVP may also answer `201` on create.
- Config reads answer JSON. The original uses the vendor media types above; the MVP may use
  `application/json`. Clients must accept unknown fields.
- Errors use the error body, except delete, which uses the delete report (REQ-REPOS-016).

## Requirements

### Create

**REQ-REPOS-001 [MVP]** When an admin sends `PUT $AF/api/repositories/<key>` with
`{"key":"<key>","rclass":"local","packageType":"generic"}`, the system shall create a local
repository and answer `200` (or `201`). Afterwards `GET $AF/api/repositories/<key>` shall
answer `200` with a JSON config containing `key`, `rclass` = `local`, `packageType` =
`generic`, and defaults for omitted fields: `includesPattern` = `**/*`, `excludesPattern` =
`""`, `description` = `""`, `blackedOut` = `false` *(observed)*.

**REQ-REPOS-002 [MVP]** When an admin creates a repository with `rclass` = `remote` and a
`url`, the system shall store it, and the config read back shall contain that `url`
verbatim, `offline` = `false`, and `username` / `password` fields. Observed defaults the MVP
should copy: `retrievalCachePeriodSecs` 7200, `missedRetrievalCachePeriodSecs` 1800,
`assumedOfflinePeriodSecs` 300, `socketTimeoutMillis` 15000, `storeArtifactsLocally` true,
`hardFail` false, `remoteRepoChecksumPolicyType` `generate-if-absent`.

**REQ-REPOS-003 [MVP]** When an admin creates a repository with `rclass` = `virtual`,
`repositories` = `[k1,k2,...]` and optionally `defaultDeploymentRepo`, the system shall store
it, and the config read back shall contain `repositories` in the order given and the same
`defaultDeploymentRepo`. `repositories` may be empty or omitted (empty virtual).

**REQ-REPOS-004 [MVP]** When the body of a create omits `key`, the system shall take the key
from the path. When the body has a `key` that differs from the path, the system shall answer
`400` and create nothing *(observed)*.

**REQ-REPOS-005 [MVP]** When a create names a key that already exists (in any class), the
system shall answer `400` with an error body and leave the existing config unchanged
*(observed: message mentions "already exists")*.

**REQ-REPOS-006 [MVP]** When a create body has no `rclass`, the system shall answer `400`
("Missing repository type"). When the body is not valid JSON, it shall answer `400`. When
the request content type is not JSON, it shall answer `415`. In each case nothing is created
*(observed)*.

**REQ-REPOS-007 [MVP]** When a create uses a key that contains characters other than
letters, digits, `-`, `_` and `.` (for example a space or `@`), or is longer than 64
characters, the system shall answer `400` and create nothing. Keys made of letters, digits,
`.`, `_` and `-` shall be accepted *(observed)*. (The docs also say a key may not start with
a digit, but the original accepts `1abc`; the MVP shall accept it too.)

**REQ-REPOS-008 [MVP]** When a create asks for a remote repository whose key ends in
`-cache`, the system shall answer `400`, because that suffix is reserved for cache
repositories *(observed)*.

**REQ-REPOS-009 [MVP]** When a create asks for a remote repository without `url`, or with a
`url` that is not an absolute http(s) URL, the system shall answer `400` *(observed)*.

**REQ-REPOS-010 [MVP]** When a create asks for a virtual repository that lists a key which
does not exist, the system shall answer `400`. When a virtual of a non-generic package type
lists a member of a different package type, the system shall answer `400`. A `generic`
virtual shall accept members of any package type *(observed)*.

### Read

**REQ-REPOS-011 [MVP]** When an admin sends `GET $AF/api/repositories/<key>` for a key that
does not exist, the system shall answer `404` with an error body. (The docs say `404`; the
original answers `400` "Bad Request" on this endpoint. The MVP follows the docs; the test
accepts both.)

**REQ-REPOS-019 [MVP]** When a user sends `GET $AF/api/repositories`, the system shall answer
`200` with a JSON array of `{key, type, description, url, packageType}` where `type` is
`LOCAL`, `REMOTE` or `VIRTUAL`; `url` is `$AF/<key>` for local and virtual repositories and
the upstream URL for remote ones; `packageType` is the display name (e.g. `Generic`, `Npm`,
`Docker`). Cache repositories (`<key>-cache`) shall not appear *(observed)*.

**REQ-REPOS-020 [MVP]** When the list request has `type=local|remote|virtual` and/or
`packageType=<type>`, the system shall return only matching entries. `packageType` shall
match case-insensitively. An unknown `type` value shall yield `200` with `[]` *(observed)*.

**REQ-REPOS-021 [MVP]** When the list request has `limit=<n>` (1..1000) and optional
`offset=<m>` (>= 0, default 0), the system shall return at most `n` entries starting at `m`,
and set `X-Total-Count`, `X-Result-Offset` and `X-Result-Limit`. Without `limit` no
pagination headers are sent. `offset` without `limit`, or a `limit` outside 1..1000, shall
answer `400` with an error body *(observed: "offset requires limit", "limit must be between 1
and 1000")*.

**REQ-REPOS-022 [MVP]** When an admin sends `GET $AF/api/repositories/configurations`, the
system shall answer `200` with a JSON object whose keys are class names (`LOCAL`, `REMOTE`,
`VIRTUAL`, ...) and whose values are arrays of full configs, each carrying `key` and
`rclass` *(observed)*.

### Update

**REQ-REPOS-012 [MVP]** When an admin sends `POST $AF/api/repositories/<key>` with a partial
JSON config, the system shall change only the given fields, keep all other fields as they
were, and answer `200` (text). A full config is also accepted *(observed)*.

**REQ-REPOS-013 [MVP]** When an update would change `rclass` or `packageType`, the system
shall answer `400` and change nothing. When an update body has a `key` different from the
path, the system shall reject it (`409` observed; `400` acceptable) *(observed)*.

**REQ-REPOS-014 [MVP]** When an update targets a key that does not exist, the system shall
answer `404` with an error body *(observed)*.

**REQ-REPOS-015 [MVP]** When a create or update body contains fields the system does not
know, the system shall ignore them and still answer `200` *(observed for update)*.

### Delete

**REQ-REPOS-016 [MVP]** When an admin sends `DELETE $AF/api/repositories/<key>` for an
existing repository, the system shall remove the config and all its content and answer
`200` with `{"repoKey":"<key>","statusMsg":"...","deletedArtifactsCount":<int>,
"success":true}`. Afterwards the config shall not be found, and a new repository created with
the same key shall start empty *(observed)*.

**REQ-REPOS-017 [MVP]** When the key to delete does not exist, the system shall answer `404`
with the same report shape (`success` is `true` on the original; the MVP may send `false`)
*(observed)*.

**REQ-REPOS-018 [MVP]** When a repository is deleted, the system shall remove its key from
the `repositories` list of every virtual repository that included it *(observed)*.

### Access control

**REQ-REPOS-023 [MVP]** When any management call (`GET/PUT/POST/DELETE
$AF/api/repositories...`) arrives without credentials, the system shall answer `401` with a
`WWW-Authenticate: Basic ...` header and an error body. With wrong credentials it shall
answer `401` *(observed)*.

**REQ-REPOS-024 [MVP]** When an authenticated non-admin user tries to create, update or
delete a repository, the system shall answer `403` and change nothing.

**REQ-REPOS-025 [MVP]** When a remote repository is created with a `password`, the system
shall store it so that no config read (`GET $AF/api/repositories/<key>`, the configurations
listing) returns the plaintext. The original returns an encrypted token in its place
*(observed)*; the MVP may return an empty string or a placeholder.

### Generic content

**REQ-REPOS-026 [MVP]** When a client sends `PUT $AF/<local>/<path>` with a body, the system
shall store the file and answer `201` with a `Location` header pointing at the file and a JSON
body `{repo, path, created, createdBy, downloadUri, mimeType, size, checksums:{sha1, md5,
sha256}, originalChecksums}` (`path` starts with `/`; `size` is a string on the original).
`GET $AF/<local>/<path>` shall then answer `200` with the same bytes and the headers
`X-Checksum-Sha1`, `X-Checksum-Sha256`, `X-Checksum-Md5` and `X-Artifactory-Filename`
matching the content *(observed)*.

**REQ-REPOS-027 [MVP]** When a client sends `DELETE $AF/<local>/<path>` for an existing file,
the system shall remove it and answer `204`; a later `GET` shall answer `404` *(observed)*.

**REQ-REPOS-028 [MVP]** When a client sends `GET $AF/api/storage/<repo>/<path>` for a file,
the system shall answer `200` with JSON containing `repo`, `path`, `created`, `lastModified`,
`downloadUri`, `size` and `checksums.{sha1,md5,sha256}`; for a folder it shall answer `200`
with `repo`, `path` and a `children` array. For a missing path it shall answer `404` with an
error body *(observed)*.

**REQ-REPOS-029 [MVP]** When a client requests `GET $AF/<repo>/<path>` for a path that does
not exist, the system shall answer `404` with an error body *(observed)*.

**REQ-REPOS-030 [MVP]** When a client deploys to a remote repository, the system shall
refuse and store nothing (`404` "Could not find a local repository ... to deploy to"
observed; `400`/`403`/`405` acceptable).

### Remote repositories

**REQ-REPOS-031 [MVP]** When a client requests `GET $AF/<remote>/<path>` for a path that is
not yet cached, the system shall fetch `<url>/<path>` from the upstream, answer `200` with its
bytes, and keep a copy, so that `GET $AF/api/storage/<remote>-cache/<path>` and
`GET $AF/<remote>-cache/<path>` then answer `200`. Before the first fetch the storage call
answers `404`. The response carries `X-Artifactory-Origin-Remote-Path` with the upstream URL
on the original (informational).

**REQ-REPOS-032 [MVP]** While a remote repository has `offline` = `true`, the system shall
serve cached paths (`200`) and answer `404` for paths that are not cached, without contacting
the upstream *(observed)*.

### Virtual repositories

**REQ-REPOS-033 [MVP]** When a client requests `GET $AF/<virtual>/<path>`, the system shall
return the file from the first member, in `repositories` order, that has it, and `404` when no
member has it. Local members and remote caches are searched before remote upstreams (docs);
among members of the same kind the list order decides. Reordering `repositories` with an
update shall change which copy is served *(observed)*.

**REQ-REPOS-034 [MVP]** When no local member has the requested path and a remote member's
upstream does, the system shall fetch it through that remote (filling its cache) and answer
`200` *(observed)*.

**REQ-REPOS-035 [MVP]** When a client deploys `PUT $AF/<virtual>/<path>` and the virtual has
`defaultDeploymentRepo` set, the system shall store the file in that local repository and
answer `201` with `repo` = that local key and a `Location` under it. When no
`defaultDeploymentRepo` is set, it shall answer `405` and store nothing *(observed)*.

**REQ-REPOS-036 [MVP]** When a virtual repository includes another virtual repository, the
system shall resolve through the inner one's members as if they were listed in its place
*(observed)*. Resolution shall always terminate, even when virtuals include each other
(the original accepts such a cycle and still answers normally: a hit is served, a miss is
`404`). Refusing the configuration update that would close the cycle with `400` also meets this
requirement.

### Patterns and blackout

**REQ-REPOS-037 [MVP]** While a repository has `includesPattern` / `excludesPattern` (Ant-style
comma-separated lists; a path is served when it matches an include and no exclude), the
system shall answer `404` to `GET` of a non-matching path and `409` to `PUT` of a
non-matching path, for admins too. A virtual shall skip that member for such a path and
continue with the next one *(observed)*.

**REQ-REPOS-038 [MVP]** While a repository has `blackedOut` = `true`, the system shall refuse
to serve or accept content (`404` observed for both `GET` and `PUT`; `403` acceptable), and
virtual repositories shall skip it. Setting `blackedOut` back to `false` shall restore access
with the content intact *(observed)*.

**REQ-REPOS-039 [MVP]** The system shall treat repository keys as case-sensitive: after
creating `abcUP`, `GET $AF/api/repositories/abcup` shall not find it *(observed)*.

### Clients

**REQ-REPOS-040 [MVP]** When an operator runs `jf rt repo-create <template.json>`,
`jf rt repo-update <template.json>` and `jf rt repo-delete <key> --quiet` against the system,
each command shall exit 0 and have the same effect as the corresponding REST call.

### LATER

**REQ-REPOS-041 [LATER]** When an admin sends `PUT $AF/api/v2/repositories/batch` with a JSON
array of configs, the system shall create all of them and answer `201` (text, one line per
repo), or create none and answer `400` if any config is invalid or its key exists
*(observed)*.

**REQ-REPOS-042 [LATER]** When an admin sends `POST $AF/api/v2/repositories/batch` with an array
of partial configs (each with `key`), the system shall update each and answer `200`
*(observed)*.

**REQ-REPOS-043 [LATER]** When an admin sends `DELETE $AF/api/v2/repositories/batch` with a JSON
array of keys, the system shall delete each and answer `200` with `{"reports":[<delete
report>...]}` (`207` on mixed results). An empty array answers `400` with
`{"statusMessage":"..."}` *(observed)*.

**REQ-REPOS-044 [LATER]** When an admin sends `GET $AF/api/v2/repositories/batch?names=a&names=b`
(repeated parameter), the system shall answer `200` with an object keyed by repo key; unknown
keys are omitted. A comma-separated single `names` value matches nothing on the original
*(observed)*.

**REQ-REPOS-045 [LATER]** When an admin sends `GET $AF/api/v2/repositories/<key>`, the system
shall return only the fields relevant to the package type, with `type` (lower case class)
in the body, and `404` with an error body for a missing key *(observed)*.

**REQ-REPOS-046 [LATER]** When an admin sends `GET $AF/api/repositories/existence?type=<t>...`,
the system shall answer `200` with `{exists, matchingRepoTypes, projectKey}` *(observed)*.

**REQ-REPOS-047 [LATER]** Project assignment (`projectKey`, `environments`), project-scoped
remotes (`projectScopedReadUpstream`, `upstreamRepoKey`) and sharing.

**REQ-REPOS-048 [LATER]** Federated repositories (`rclass` = `federated`, `members`) and smart
remotes (`contentSynchronisation.enabled`).

**REQ-REPOS-049 [LATER]** `priorityResolution` on members shall take precedence over list order
when a virtual merges metadata.

**REQ-REPOS-050 [LATER]** When `artifactoryRequestsCanRetrieveRemoteArtifacts` is `false` on a
virtual (the default), requests from another instance of the product shall be served from
remote caches only.

**REQ-REPOS-051 [LATER]** When a create names an unknown `packageType` (or none), the original
silently creates a `generic` repository *(observed)*. Decide whether the MVP copies this or
answers `400`.

**REQ-REPOS-052 [LATER]** Delete of a repository whose artifacts cannot all be removed shall
answer `207` and keep the config; a delete already in progress shall answer `202`.

**REQ-REPOS-053 [LATER]** Folder listings, archive browsing, download/CDN redirect, signed URL
TTL (`signedUrlTtl`), property sets and repository layouts.

## Testability

`conformance/tests/repos.sh` has one test per [MVP] requirement, `t_repos_<nnn>` for
REQ-REPOS-<nnn> (001-040). Caveats:

- **REQ-REPOS-011, 013, 030, 038** accept a small set of status codes, because the original
  and the docs disagree or the docs give none.
- **REQ-REPOS-024** needs a second, non-admin account: `EP_NONADMIN_USER` /
  `EP_NONADMIN_PASSWORD`. It skips when they are unset, because the suite deliberately does
  not create users (that belongs to the security area).
- **REQ-REPOS-031, 032, 034** need outbound access from the system under test to a
  static file host: `EP_GENERIC_UPSTREAM` (default `https://repo1.maven.org/maven2/`) with
  the paths `junit/junit/4.13.2/junit-4.13.2.pom` and `junit/junit/4.13.1/junit-4.13.1.pom`.
- **REQ-REPOS-032** can only show that uncached paths are refused while offline; that the
  upstream is not contacted at all is not observable from outside.
- **REQ-REPOS-036** also closes a cycle (inner includes outer). It accepts either a `400` on
  that update, or `200` followed by a served hit and a `404` miss within 60 s per request.
- **REQ-REPOS-040** needs `jf` on the test host. `jf` checks templates on the client:
  `repo-update` fails ("unsupported rclass") unless the template carries `rclass`, so the
  test sends full templates. The test configures `jf` with `--password-stdin` instead of
  lib's `jf_config` (see Open question 7).
- Verified: the whole file was run against the original (`EP_URL=$EP_ORIG_URL`) on
  2026-11-20: 38 pass, 1 skip (024, no non-admin account), 1 fail (040, the template
  problem above). After the fix, 040 was re-run on its own and passed. Every probe
  repository was cleaned up.
- **REQ-REPOS-033** cannot test the "locals before remote upstream" rule, only list order
  among locals, because it would need an upstream with a known conflicting file.

[LATER] requirements have no tests.

## Open questions

1. `check-original.sh` decides "unlicensed" from `GET /api/system/licenses`. The hosted
   original answers `400` there but is fully functional, so the original run gets skipped.
   Should the check fall back to a functional probe, e.g. creating and deleting a generic
   local repository?
2. Missing repo on `GET $AF/api/repositories/<key>`: should the MVP copy the original's `400`
   or follow the docs' `404`? The spec picks `404`, and the v2 endpoint answers `404` on the
   original.
3. Blacked-out `PUT` answers `404` on the original. `403` would be clearer. Copy it or not?
4. Unknown `packageType` silently becomes `generic` on the original (REQ-REPOS-051). This
   is risky for automation, where a typo yields a working but wrong repository. Recommendation:
   answer `400` in the MVP.
5. Cyclic virtual nesting is accepted by the original. Recommendation: reject with `400` at
   create/update time.
6. Should the MVP return remote `password` as an encrypted token (original), as `""`, or
   omit it? Clients that read a config, edit it and POST it back must not wipe the stored
   password in any of these cases.
7. Suite defect (not product behaviour): `lib.sh` `jf_config` runs
   `jf config add ... --password "$EP_PASSWORD"` through `run_cmd`, which logs the full
   command line, so a failing jf test prints the target password into TAP output and
   `results/*.tap`. It should use `--password-stdin` (as `t_repos_040` now does).
