# Proxy (pull-through caching) - behaviour specification

Clean-room specification of how the original artifact repository acts as a caching proxy
for public registries: remote repositories that fetch from an upstream on demand and keep a
copy, and virtual repositories that put a local and a remote repository behind one URL. It is
written from the public documentation mirror (`areas/proxy.txt`) and from black-box probing
of the reference instance. Everything is in our own words. Only identifiers, paths, header
names, JSON field names and status codes are quoted.

This is the area that replaces what an internal mirror does today: a container registry
proxy for `docker.io` and `quay.io`, and package proxies for PyPI, npm and Maven Central.

## Evidence and confidence

- Reference instance: the hosted trial at `EP_ORIG_URL` (`X-JFrog-Version:
  Artifactory/7.178.3`). It is fully functional and can reach the public internet. Probe
  repositories (`pxprobe-*`) were created there on 2026-11-20, used and then deleted.
- *(observed)* means confirmed on the wire against that instance. *(docs)* means taken from
  the documentation only.
- Several behaviours (upstream credentials, metadata TTL, missed-404 cache, zap) were probed
  with a **self-referential remote**: a remote repository whose `url` points back at a local
  repository on the same instance. That gives an upstream the test controls, without any
  internet dependency. The conformance tests use the same trick.
- Boundaries with other areas:
  - `repos` owns the repository CRUD API, key rules, `-cache` naming, `offline` as a
    stored flag, write-only upstream password (REQ-REPOS-025), and generic remote/virtual
    resolution order (REQ-REPOS-031..036).
  - `npm`, `pypi` and `maven` own their wire formats, including the URL rewriting in
    proxied metadata (packument tarball URLs, PyPI `href`s) and virtual metadata merging.
  - `oci` owns the registry protocol for local repositories (push, delete, referrers).
  - This area owns **caching policy and pull-through behaviour**: what gets fetched, when,
    with which credentials, how long it is kept, how it is invalidated, and how real
    clients use it, including container pulls through remote and virtual repositories.

## Purpose

Let developers and CI pull every external dependency through one internal endpoint, so that
builds keep working when an upstream is slow, rate limited or down, each file crosses the
internet once, and administrators control which upstreams exist and with which credentials.

## Terms

- `$AF` = `$EP_URL/artifactory`. `$REG` = host[:port] of `$EP_URL` (the registry name a
  container client uses).
- **remote** - repository with `rclass:"remote"` and an upstream `url`.
- **cache repo** - the companion `<remoteKey>-cache`, readable like a local repository,
  holding everything the remote has fetched.
- **metadata** - files that can change upstream under the same path: npm packuments, PyPI
  simple pages, `maven-metadata.xml`, container manifests addressed by **tag**, tag lists.
  **Immutable files** are everything else: tarballs, wheels, jars, POMs, container blobs
  and manifests addressed by **digest**.
- **error body** - `{"errors":[{"status":<int>,"message":"<text>"}]}`. For registry
  (`/v2/`) paths the error body follows the distribution spec instead:
  `{"errors":[{"code":"<CODE>","message":"<text>","detail":{...}}]}`.

## Scope

**In (MVP)**

- Remote repositories of `packageType` `docker`, `npm`, `pypi`, `maven` and `generic`,
  with optional upstream `username` / `password` (or token as password).
- Container registry endpoint with the **repository path method**: image name
  `$REG/<repoKey>/<image>`, wire path `/v2/<repoKey>/<image>/...`, plus the equivalent API
  path `$AF/api/docker/<repoKey>/v2/<image>/...`. Bearer token handshake and Basic auth.
- Docker Hub specifics: single-segment names map to `library/<name>`.
- Pull-through for manifests (by tag and digest), blobs, `HEAD` and tag lists, for remote
  and virtual docker repositories; push through a virtual into its default local repository.
- Caching rules: immutable files kept forever; metadata re-validated after
  `retrievalCachePeriodSecs`; upstream 404s remembered for
  `missedRetrievalCachePeriodSecs`; `offline` serves only cached content.
- Cache management: read and delete in `<key>-cache`, zap (`POST $AF/api/zap/...`).
- Upstream failure handling: unknown host / connection errors, `hardFail`.
- Real clients: `podman pull`, `skopeo copy|inspect`, a `registries.conf` mirror entry
  (as used by buildah/podman/skopeo), `pip install`, `npm install`, `mvn dependency:get`,
  each through a remote and through a virtual that also contains a local repository.

**Out (LATER or never)**

- Docker subdomain and port access methods, `dockerProjectId`, `_catalog` across remotes.
- Foreign layers / `externalDependenciesEnabled`, `resolveDockerTagsByTimestamp`,
  `maxUniqueTags` on remotes, virtual-level `virtualRetrievalCachePeriodSecs`.
- `assumedOfflinePeriodSecs` retry/backoff semantics, `metadataRetrievalTimeoutSecs`
  stale-serving, `socketTimeoutMillis`, outbound HTTP proxies (`proxy`, `disableProxy`),
  `localAddress`, client TLS certificates towards the upstream, `allowAnyHostAuth`,
  `enableCookieManagement`, `customHttpHeaders`, `propagateQueryParams`,
  `bypassHeadRequests`, `blockMismatchingMimeTypes`, `disableUrlNormalization`.
- `storeArtifactsLocally:false` (stream without caching), `unusedArtifactsCleanupPeriodHours`
  and the cleanup job, global offline mode.
- Smart remotes (`contentSynchronisation`, remote browsing, property sync), replication.
- Scanning/curation blocks on cached downloads, remote download statistics.
- Remote package types other than the five above (Go, Helm, NuGet, Cargo, ...).

## Common wire conventions

- Content of a remote is read at `GET $AF/<remoteKey>/<path>` (generic, Maven) and at the
  package APIs `$AF/api/npm/<key>/...`, `$AF/api/pypi/<key>/simple/...`, and the registry
  paths above.
- A successful pull-through response carries the upstream bytes, the usual checksum headers
  (`X-Checksum-Sha1`, `X-Checksum-Sha256`, `X-Checksum-Md5`) for files, and on the original
  `X-Artifactory-Origin-Remote-Path: <upstream URL>` *(observed, informational; also present
  on cache hits, so it does not tell hit from miss)*. The MVP should send it; tests don't
  require it.
- The cache repo is not a repository config of its own: `GET $AF/api/repositories/<key>-cache`
  answers `400` on the original *(observed)*.

## Requirements

### Remote repository configuration

**REQ-PROXY-001 [MVP]** When an admin creates a remote repository
(`PUT $AF/api/repositories/<key>`, body `{"rclass":"remote","packageType":<t>,"url":<u>}`)
without cache settings, the system shall store and return (`GET`) these defaults
*(observed)*:

| field | default |
|-------|---------|
| `retrievalCachePeriodSecs` | `21600` for `docker`, `7200` for other types |
| `missedRetrievalCachePeriodSecs` | `1800` |
| `assumedOfflinePeriodSecs` | `300` |
| `metadataRetrievalTimeoutSecs` | `60` |
| `socketTimeoutMillis` | `15000` |
| `offline`, `hardFail` | `false` |
| `storeArtifactsLocally` | `true` |
| `enableTokenAuthentication` | `true` for `docker` |

Integer fields given in the body shall be stored as given and returned by `GET`. A create or
update whose `retrievalCachePeriodSecs` is lower than its (possibly defaulted)
`metadataRetrievalTimeoutSecs` shall be rejected with `400` and an error body naming both
fields *(observed: `retrievalCachePeriodSecs:30` with the default timeout `60` is refused)*.

**REQ-PROXY-002 [MVP]** When a remote is created or updated with `username` and `password`,
the system shall use them as HTTP Basic credentials towards the upstream (and, for docker
upstreams, to obtain the upstream's bearer token). `GET` shall return `username` as given and
shall never return the password in clear (see REQ-REPOS-025) *(observed)*.

**REQ-PROXY-003 [MVP]** When an upstream requires authentication and the remote has no
credentials, the system shall answer a pull with `404` and an error body, and cache nothing.
With correct credentials the same pull shall answer `200` *(observed with a
self-referential generic remote)*.

**REQ-PROXY-004 [MVP]** When a docker remote has wrong upstream credentials, the system shall
fail the pull with a client error and a registry error body (`404` observed, message names
the invalid credentials), never `200` and never a cached object.

### Container registry endpoint

**REQ-PROXY-005 [MVP]** When a client sends `GET /v2/` without credentials, the system shall
answer `401` with `Docker-Distribution-Api-Version: registry/2.0` and
`WWW-Authenticate: Bearer realm="<token URL>",service="<REG>"`. With valid Basic credentials
it shall answer `200` *(observed; the original's realm is
`$AF/api/docker/null/v2/token`, `/v2/token` also works)*.

**REQ-PROXY-006 [MVP]** When a client sends `GET <realm>?service=<REG>&scope=repository:<repoKey>/<image>:pull`
with Basic credentials, the system shall answer `200` with JSON `{"token":<string>,
"expires_in":<int>}`, and `Authorization: Bearer <token>` shall then be accepted on registry
paths for that scope *(observed)*. Basic credentials sent directly on registry paths shall
also be accepted *(observed)*.

**REQ-PROXY-007 [MVP]** When a client requests `GET /v2/<repoKey>/<image>/manifests/<tag>`
for a docker remote, with an `Accept` header listing OCI index/manifest and Docker manifest
list/v2 media types, the system shall fetch the manifest from the upstream (if not cached or
expired) and answer `200` with the upstream bytes unchanged, `Content-Type` equal to the
manifest's media type, and `Docker-Content-Digest: sha256:<hex>` equal to the sha256 of the
body. `GET $AF/api/docker/<repoKey>/v2/<image>/manifests/<tag>` shall answer the same
*(observed)*.

**REQ-PROXY-008 [MVP]** When a docker remote's `url` is Docker Hub
(`https://registry-1.docker.io/`) and the image name has a single path segment, the system
shall request `library/<name>` upstream, so that `<repoKey>/alpine` and
`<repoKey>/library/alpine` return the same manifest *(observed)*.

**REQ-PROXY-009 [MVP]** When a client sends `HEAD` for a manifest, the system shall answer
`200` with `Docker-Content-Digest` and `Content-Length` and no body *(observed)*.

**REQ-PROXY-010 [MVP]** When the upstream has no such tag, the system shall answer `404` with
a registry error body whose `code` is `MANIFEST_UNKNOWN` *(observed)*.

**REQ-PROXY-011 [MVP]** When a client requests `GET /v2/<repoKey>/<image>/blobs/<digest>`
for a blob referenced by a pulled manifest, the system shall return bytes whose sha256 equals
`<digest>` (directly or after a redirect the client follows). Requests for manifests by
digest shall work the same way *(observed through skopeo/podman pulls)*.

**REQ-PROXY-012 [MVP]** When a client requests `GET /v2/<repoKey>/<image>/tags/list` on a
docker remote, the system shall answer `200` with `{"name":"<image>","tags":[...]}`; `n`
limits the count *(observed; upstream image name, e.g. `library/alpine`)*.

**REQ-PROXY-013 [MVP]** When a client pushes a manifest to a docker **remote**, the system
shall reject it with a client error and store nothing (registry error "Unable to upload a
manifest to a remote repository" observed).

### Real container clients

**REQ-PROXY-014 [MVP]** When a user runs `podman login $REG` and
`podman pull $REG/<remoteKey>/library/<image>:<tag>` against a remote for Docker Hub, the
pull shall succeed and yield the upstream image: the pulled image id equals the upstream config
digest for the pulled platform, and the remote serves the tag with the upstream manifest digest
*(observed)*.

**REQ-PROXY-015 [MVP]** When a user runs `skopeo copy docker://$REG/<remoteKey>/<ns>/<image>:<tag>
dir:<d>` against a remote for `https://quay.io/`, the copy shall succeed and the image config
and layers shall match their digests *(observed with `quay.io/prometheus/busybox`)*.

**REQ-PROXY-016 [MVP]** When a client uses a `registries.conf` with
`[[registry]] prefix = "docker.io"` and a `[[registry.mirror]] location = "$REG/<remoteKey>"`
(or `location = "$REG/<remoteKey>"` directly for a prefix such as `quay.io/<ns>`), a pull of
`docker.io/library/<image>:<tag>` (or `quay.io/<ns>/<image>:<tag>`) shall be served by the
system: the client requests `/v2/<remoteKey>/library/<image>/manifests/<tag>`, and afterwards
the image is present in `<remoteKey>-cache` *(observed with skopeo; buildah and podman read
the same file format)*.

### Caching

**REQ-PROXY-017 [MVP]** When a pull through a docker remote succeeds, the system shall keep
the manifest and blobs in `<remoteKey>-cache`, so that
`GET $AF/api/storage/<remoteKey>-cache/<image>/<tag>/` answers `200` and lists a manifest file
(`list.manifest.json` for an index/list, `manifest.json` for a single manifest) *(observed)*.

**REQ-PROXY-018 [MVP]** When a file has been fetched once through a remote and the remote is
then set `offline:true`, the system shall serve the same request again from the cache with
`200` and identical bytes; this holds for immutable files and for metadata (npm packument,
docker manifest by tag) *(observed for docker, npm; docs for others)*. A path that was never
fetched shall answer `404` while offline (see REQ-REPOS-032).

**REQ-PROXY-019 [MVP]** When an immutable file is in the cache and the upstream later serves
different bytes under the same path, the system shall keep serving the cached copy, also
after a zap; only deleting it from the cache (REQ-PROXY-024) shall cause a re-fetch
*(observed)*.

**REQ-PROXY-020 [MVP]** While a cached metadata file is younger than
`retrievalCachePeriodSecs`, the system shall serve it from the cache without re-validating,
even if the upstream has changed. After that period has passed, the next request shall
re-fetch it from the upstream and serve the new content (documented minimum period 30 s)
*(observed with `maven-metadata.xml`, 3600 s vs 30 s)*.

**REQ-PROXY-021 [MVP]** When the upstream answers `404` for a path, the system shall answer
`404` and remember the miss for `missedRetrievalCachePeriodSecs`: requests in that window
answer `404` without asking the upstream, even if the file has appeared there since. With
`missedRetrievalCachePeriodSecs:0` the next request shall go upstream and answer `200` once
the file exists *(observed)*.

**REQ-PROXY-022 [MVP]** When a file is fetched through a remote, the system shall record its
origin: `GET $AF/api/storage/<key>-cache/<path>` answers `200` with `repo` =
`<key>-cache`, `path`, `downloadUri`, and `remoteUrl` = the upstream URL it was fetched from
*(observed)*. `GET $AF/<key>-cache/<path>` shall return the cached bytes.

### Cache management

**REQ-PROXY-023 [MVP]** When a user with manage or delete rights sends
`POST $AF/api/zap/<key>-cache` or `POST $AF/api/zap/<key>-cache/<path>`, the system shall
answer `200` (original: `text/plain` "Completed zapping cache in path ..."; docs show
`{"Message": ...}`; clients must not parse it), mark cached metadata under that path as
expired so it is re-fetched on next request, and forget remembered misses there. It shall not
delete files or change immutable ones *(observed)*. Zap on a key that is not a cache repo
(local, unknown, and on the original also the remote key itself) answers `400` with an error
body; anonymous answers `401` *(observed)*. Note: the re-fetch after zap is conditional on the
upstream's `Last-Modified`, which has one-second resolution. An upstream change made within the
same second as the cached copy is therefore not seen even after zap *(observed)*. Tests must
let at least a second pass between the two upstream versions.

**REQ-PROXY-024 [MVP]** When an admin sends `DELETE $AF/<key>-cache/<path>`, the system
shall answer `204` and remove the cached copy; the next request through the remote shall
fetch the current upstream bytes *(observed)*.

**REQ-PROXY-025 [MVP]** When a client deploys (`PUT`) into `<key>-cache`, the system shall
refuse and store nothing (`404` observed; `400`/`403`/`405` acceptable).

### Upstream failure

**REQ-PROXY-026 [MVP]** When the upstream cannot be reached (unknown host, refused, timeout)
and `hardFail` is `false`, the system shall answer `404` with an error body that names the
failure; a cached copy, if any, shall still be served. When `hardFail` is `true`, it shall
answer a server error (`500` observed; any `5xx` acceptable) *(observed)*.

### Package clients through remote and virtual repositories

**REQ-PROXY-027 [MVP]** When pip is configured with
`index-url = $AF/api/pypi/<remoteKey>/simple` (remote `url` `https://files.pythonhosted.org`),
`pip install <project>==<v>` shall succeed, the wheel shall then be present in
`<remoteKey>-cache`, and a second install into a fresh environment with the remote set
`offline` shall also succeed *(observed)*.

**REQ-PROXY-028 [MVP]** When a pypi virtual repository lists a local repository and a remote,
`pip install <local project>` through `$AF/api/pypi/<virtualKey>/simple` shall install the
local project **and** its dependency that exists only upstream *(observed)*.

**REQ-PROXY-029 [MVP]** When npm's registry is `$AF/api/npm/<remoteKey>/` (remote `url`
`https://registry.npmjs.org`), `npm install <pkg>@<v>` shall succeed, the tarball shall be in
`<remoteKey>-cache/<pkg>/-/<pkg>-<v>.tgz`, and a second install with an empty npm cache and
the remote `offline` shall succeed *(observed)*.

**REQ-PROXY-030 [MVP]** When an npm virtual repository lists a local repository (also its
`defaultDeploymentRepo`) and a remote, a package published through the virtual that depends
on a public package shall install from the virtual URL, pulling the dependency through the
remote *(observed)*.

**REQ-PROXY-031 [MVP]** When Maven uses a remote for Maven Central
(`https://repo1.maven.org/maven2/`) as `<mirrorOf>*</mirrorOf>`, `mvn dependency:get
-Dartifact=<g:a:v>` shall succeed, the jar shall be in `<remoteKey>-cache`, and a second run
with an empty local repository and the remote `offline` shall succeed *(observed)*.

**REQ-PROXY-032 [MVP]** When a maven virtual repository lists a local repository and a remote
for Maven Central and is used as the only mirror, `mvn dependency:get` shall resolve both an
artifact that exists only in the local repository and one that exists only upstream
*(observed)*.

**REQ-PROXY-033 [MVP]** When a docker virtual repository lists a local docker repository
(also `defaultDeploymentRepo`) and a docker remote, a pull of a public image through
`$REG/<virtualKey>/...` shall succeed via the remote, an image pushed to
`$REG/<virtualKey>/<name>:<tag>` shall land in the local repository, and that image shall be
pullable through the virtual *(observed)*.

**REQ-PROXY-034 [MVP]** When credentials for a private upstream image are configured on a
docker remote (Docker Hub or quay.io, `username` + access token as `password`), a pull of
that private image through the remote shall succeed, and the same pull through a remote
without credentials shall fail. *(docs; needs operator-supplied credentials, see Testability)*

### LATER

**REQ-PROXY-035 [LATER]** After a connection error the system shall treat the remote as
offline for `assumedOfflinePeriodSecs` (with increasing retries), serving cache only; `0`
disables this.

**REQ-PROXY-036 [LATER]** When re-validating metadata takes longer than
`metadataRetrievalTimeoutSecs`, the system shall serve the stale cached copy.

**REQ-PROXY-037 [LATER]** `storeArtifactsLocally:false` shall stream upstream content without
caching; `unusedArtifactsCleanupPeriodHours` shall drive removal of cached files not
downloaded for that long.

**REQ-PROXY-038 [LATER]** Outbound proxy (`proxy`, `disableProxy`), `socketTimeoutMillis`,
`localAddress`, client certificates, `customHttpHeaders`, `propagateQueryParams`,
`bypassHeadRequests`, `allowAnyHostAuth`, `enableCookieManagement`,
`blockMismatchingMimeTypes`, `disableUrlNormalization` shall shape upstream requests.

**REQ-PROXY-039 [LATER]** Docker subdomain and port access methods; foreign layers and
`externalDependenciesEnabled`; `resolveDockerTagsByTimestamp`; `maxUniqueTags` on remotes.

**REQ-PROXY-040 [LATER]** A virtual repository shall cache its merged metadata for
`virtualRetrievalCachePeriodSecs`.

**REQ-PROXY-041 [LATER]** Global offline mode shall make every remote behave as `offline`.

**REQ-PROXY-042 [LATER]** Smart remotes (another instance as upstream with
`contentSynchronisation`), remote download statistics and property synchronisation.

**REQ-PROXY-043 [LATER]** Scanning/curation policies shall be able to block download of
cached remote content.

## Testability

All 34 MVP requirements have a black-box test in `conformance/tests/proxy.sh`. Limits:

- **Upstream reachability.** Tests for docker.io, quay.io, PyPI, npm and Maven Central need
  the system under test to reach those upstreams. URLs can be overridden for an air-gapped
  setup (`EP_PX_DOCKERHUB_URL`, `EP_PX_QUAY_URL`, `EP_PX_PYPI_URL`, `EP_PX_NPM_URL`,
  `EP_PX_MAVEN_URL`). Tests 003, 019, 020, 021, 022, 023, 024 use a self-referential remote at
  `EP_PX_SELF_URL` (default `$EP_AF`, i.e. the system must reach its own public URL).
- **"Without asking the upstream"** (018, 020, 021) can't be observed directly. The tests
  prove it indirectly: offline remotes still serve the cached copy, and an upstream change is
  not visible within the cache period.
- **REQ-PROXY-020 expiry half** sleeps `retrievalCachePeriodSecs` (30 s, the documented
  minimum) plus a margin. Set `EP_PX_SKIP_SLOW=1` to skip the expiry half.
- **REQ-PROXY-034** skips unless the operator supplies `EP_PX_PRIVATE_IMAGE` (e.g.
  `quay.io/org/private:tag`), `EP_PX_PRIVATE_USER`, `EP_PX_PRIVATE_TOKEN`. When they are set,
  the test checks that the digest seen through the credentialed remote equals the digest the
  upstream serves for the same credentials, that the copied blobs match their digests, and that
  the uncredentialed remote serves no manifest. Docker Hub
  rate-limit relief with credentials is not testable black-box.
- **REQ-PROXY-016** uses `buildah pull` when buildah exists, otherwise `skopeo
  --registries-conf`. Podman on macOS runs in a VM and ignores a client-side
  `registries.conf`, so podman isn't used for this one.
- **REQ-PROXY-028** needs `twine` for the `python3` on `PATH` (skips otherwise).
- Container tests pin `--override-os linux --override-arch amd64` so they don't depend on
  the test host.

## Run against the original (2026-11-20)

All 34 tests ran against `EP_ORIG_URL`: 33 passed, and 034 was skipped because no private
image credentials were supplied. Tests 009, 020 and 028 needed one fix each and then passed
when re-run alone. No credentials appeared in the output.

## Open questions

1. **Zap on the remote key.** The original refuses `POST $AF/api/zap/<remoteKey>` (`400`) and
   only accepts `<remoteKey>-cache`. The docs show the remote key. Recommend the MVP accept
   both; the test only uses the `-cache` form.
2. **Zap response.** The original answers `text/plain`; the docs show JSON `{"Message"}`.
   Pick JSON for the MVP?
3. **Error status on upstream failure.** With `hardFail:false` an unknown host, bad
   credentials and a real 404 all answer `404`. A `502`/`504` would be more useful to
   operators. Copy the original or improve? Tests accept only `404` for now.
4. **Token realm with `null`.** The original's realm is `.../api/docker/null/v2/token`.
   Recommend the MVP advertise `$EP_URL/v2/token` (clients follow the header, so either
   works).
5. **Cache layout as API.** REQ-PROXY-017 makes `<image>/<tag>/list.manifest.json|manifest.json`
   in the cache repo visible to clients. Is that layout a contract, or should only "listable
   and non-empty" be required?
6. **Docker Hub `library/` rule.** It applies only when `url` is Docker Hub. Should it be
   keyed on the URL host, or be an explicit repo flag?
7. **Cache-period validation.** The original rejects `retrievalCachePeriodSecs` <
   `metadataRetrievalTimeoutSecs`. Copy that rule (REQ-PROXY-001 does), or clamp the timeout?
8. **Metadata expiry granularity** for container tags: the original's default is 6 h. For an
   internal mirror that follows moving tags (`latest`), is a lower default wanted?
