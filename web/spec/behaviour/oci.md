# OCI / container registry - behaviour specification

Clean-room specification of how the original artifact repository acts as a container image
registry: Docker and OCI images, OCI artifacts such as Helm charts, and the small set of
product-specific REST calls that sit next to the registry protocol. Sources: the public docs
mirror (`areas/oci.txt`), the public OCI Distribution Specification (v1.1), and black-box
probing of the reference instance with skopeo 1.x, podman 5.x, the docker CLI 29.7 (through
`jf docker`), `jf` 2.133 and curl. The prose is our own. Only identifiers, paths, header
names, media types, JSON field names, status codes and short error codes are quoted.

## Evidence and confidence

- **Reference instance.** On 2026-11-20 the reference instance at `EP_ORIG_URL` was a hosted
  trial (server header `Artifactory/7.178.3`). Repositories of package type `docker`, `oci`
  and `helmoci` could be created and used through the registry protocol with no licence step.
- **Probes run.** Requirements marked **(confirmed)** were exercised there on that date with
  throw-away repositories `ocip-*` and a build `ocipb`. All of them were deleted afterwards.
- **Unconfirmed items.** Items marked *(docs)* come from the product docs. Items marked
  *(OCI spec)* come from the public distribution spec, which the docs say the product follows.
  The `helm` client was blocked during interactive probing, so REQ-OCI-037 was first written
  from the docs. Its conformance test (helm 3, real `helm push`/`helm pull`) then passed
  against the original in the suite run.
- **Rate limiting.** The original answers `403` with a "blocked due to recurrent request
  failures, try again in N second(s)" message after a burst of failed (`401`) requests from
  one client. Tests that provoke `401` on purpose keep to one or two such requests.

## Purpose

Teams push the images they build and pull images and charts through one registry host, using
stock OCI clients (podman, skopeo, buildah, docker, helm 3.8+, oras). The registry is not a
separate product: each registry "namespace" is an ordinary repository of the artifact store,
so the same repository API, storage browser, properties, permissions and virtual aggregation
apply to images as to any other package type.

## Terms

- **repo** - an artifact-store repository (`rclass` local, remote or virtual) whose
  `packageType` is `docker`, `oci` or `helmoci`.
- **image name** - the OCI `<name>` below the repo, which may contain `/` (e.g. `team/app`).
- **reference** - a tag or a digest (`sha256:<64 hex>`).
- **registry host** - `host[:port]` of `EP_URL`. With the *repository path* method used for
  the MVP, a client addresses `<host>/<repoKey>/<image name>:<tag>`, and on the wire the first
  path segment after `/v2/` is the repo key.
- **API path** - the same registry protocol is also reachable at
  `$EP_URL/artifactory/api/docker/<repoKey>/v2/...`, where the repo key is in the prefix and
  is not repeated in the name.

## Scope

**In (MVP)**

- Local and virtual repos of type `docker`, `oci` and `helmoci`, created via the generic
  repository API (`spec/repos.md`), with the container-specific config fields echoed back.
- The OCI Distribution "pull", "push", "content discovery" and "content management" endpoints
  under `/v2/`, with Bearer-token auth (realm on the artifact store) and Basic auth.
- Monolithic and chunked blob upload, cross-repo mount fallback, blob and manifest GET/HEAD,
  range reads, image manifests and image indexes (multi-arch) in OCI and Docker schema 2 media
  types, byte-exact storage and digest preservation.
- Tag listing and the per-repo catalog, both paginated with `n`/`last` and `Link`.
- Delete by tag and by digest, plus the product's multi-arch delete and promote calls.
- The referrers API (OCI 1.1) and `OCI-Subject` on push.
- Non-image OCI artifacts, Helm charts in particular (`helm push`/`helm pull oci://`).
- Storage layout and properties of stored images as seen through the storage API.
- Pull and push through a virtual repo (member order, `defaultDeploymentRepo`).
- Real clients: podman, skopeo, docker via `jf docker` (with build-info), helm.

**Out (for the MVP; some are [LATER])**

- Remote (pull-through) container repos for docker.io, quay.io and similar. These are
  specified in `spec/proxy.md` and only referenced here.
- Subdomain and port access methods, reverse-proxy config generation, `/v2/` at a context path.
- Docker V1 registry API, schema 1 manifests and the automatic schema 1 down-conversion.
- Tag retention (`maxUniqueTags`, `dockerTagRetention`) enforcement, timestamp-based tag
  resolution in virtual repos (`resolveDockerTagsByTimestamp`), strict tag overwrite permission.
- Content trust (Notary), signature verification, download statistics sync, the
  "parent manifest lists" search, and anything from the scanning service.
- Anonymous access (it depends on the global security settings, see `spec/security.md`).

## Wire conventions (all requirements)

- Registry error bodies use the OCI shape
  `{"errors":[{"code":"<CODE>","message":"<text>","detail":<any>}]}` with `Content-Type:
  application/json`. Codes used: `UNAUTHORIZED`, `DENIED`, `NAME_UNKNOWN`, `MANIFEST_UNKNOWN`,
  `MANIFEST_INVALID`, `BLOB_UNKNOWN`, `BLOB_UPLOAD_INVALID`, `BLOB_UPLOAD_UNKNOWN`,
  `DIGEST_INVALID`, `UNSUPPORTED`. Errors raised by the generic artifact layer (e.g. "repository
  not found") may instead use the store's own shape `{"errors":[{"status":N,"message":"..."}]}`;
  clients only look at the status code there.
- Registry `401` challenges and the `/v2/<key>/...` endpoints carry
  `Docker-Distribution-Api-Version: registry/2.0`. The original leaves it off a Basic-auth `200`
  on bare `/v2/`, so clients cannot rely on it there.
- `Location` headers may be absolute URLs (the original always sends absolute URLs).
- Digests are always `sha256:` over the exact bytes received. The server never rewrites a
  manifest it stores.

## Requirements

### Repositories

**REQ-OCI-001 [MVP] (confirmed)** - When an admin `PUT`s
`/artifactory/api/repositories/<key>` with `{"rclass":"local","packageType":T}` for T in
`docker`, `oci`, `helmoci`, the system shall create the repo (`200`) and a later `GET` of the
same path shall return `packageType` T, `rclass` `local`, and the container fields with these
defaults: `dockerApiVersion` `"V2"`, `maxUniqueTags` `0`, `dockerTagRetention` `1`,
`blockPushingSchema1` `true`.

**REQ-OCI-002 [MVP] (confirmed)** - When a client sends a registry request for a repo key that
does not exist, or for a repo whose package type is not a container type (e.g. `generic`),
the system shall answer `404` and shall not create anything.

### Base endpoint and authentication

**REQ-OCI-003 [MVP] (confirmed)** - When `GET /v2/` arrives without credentials, the system
shall answer `401` with body error code `UNAUTHORIZED`, header
`Docker-Distribution-Api-Version: registry/2.0` and header
`WWW-Authenticate: Bearer realm="<EP_URL>/artifactory/api/docker/<key>/v2/token",service="<registry host>"`.
For the bare `/v2/` call, `<key>` is the literal `null` on the original; any key is acceptable.

**REQ-OCI-004 [MVP] (confirmed)** - When `GET /v2/` arrives with valid Basic credentials, the
system shall answer `200` (body `{}` or empty), so clients that send Basic auth up front work
without the token dance.

**REQ-OCI-005 [MVP] (confirmed)** - When a client calls
`GET /artifactory/api/docker/<key>/v2/token?service=<host>&scope=<scope>` with valid Basic
credentials, the system shall answer `200`, `Content-Type: application/json`, body
`{"token":"<opaque>","expires_in":<seconds>}` (the original also allows no `scope`, and any
`<key>` including `null`). With wrong credentials it shall answer `401`.

**REQ-OCI-006 [MVP] (confirmed)** - When a registry request carries
`Authorization: Bearer <token>` with a token from REQ-OCI-005, the system shall treat it as
the user who obtained the token, e.g. `GET /v2/` returns `200`.

**REQ-OCI-007 [MVP] (confirmed)** - When an unauthenticated request hits a repository
endpoint, e.g. `GET /v2/<key>/<name>/manifests/<ref>` or the API-path form, the system shall
answer `401` with `WWW-Authenticate: Bearer realm="<EP_URL>/artifactory/api/docker/<key>/v2/token",service="<host>",scope="repository:<name>:pull"`.
The realm names the repo; the scope names the image without the repo key.

**REQ-OCI-008 [MVP] (confirmed)** - When `podman login`, `skopeo login` or `docker login` is
run against the registry host with valid credentials, the system shall make the login
succeed. With a wrong password the login shall fail.

**REQ-OCI-009 [MVP]** *(docs)* - When a user without deploy permission on a repo tries to push
a blob or a manifest to it, the system shall refuse with `401` or `403` (code `DENIED` or
`UNAUTHORIZED`) and store nothing. A user with read permission only can still pull.
Testable only with a second, non-admin account (`EP_NONADMIN_USER`/`EP_NONADMIN_PASSWORD`).

### Addressing

**REQ-OCI-010 [MVP] (confirmed)** - When a client pushes `<host>/<key>/<a>/<b>:<tag>`, the
system shall treat `<key>` as the repo and `<a>/<b>` as the image name, so multi-segment names
work. The image shows up as `<a>/<b>` in the catalog of `<key>`.

**REQ-OCI-011 [MVP] (confirmed)** - When a request uses the API path
`/artifactory/api/docker/<key>/v2/<name>/{manifests|blobs|tags}/...`, the system shall behave
exactly as it does for `/v2/<key>/<name>/...`, with the same status codes, headers and bodies.

### Blob upload

**REQ-OCI-012 [MVP] (confirmed)** - When a client sends
`POST /v2/<key>/<name>/blobs/uploads/?digest=<d>` with the whole blob as body
(`Content-Type: application/octet-stream`) and the body hashes to `<d>`, the system shall
store it and answer `201` with `Docker-Content-Digest: <d>` and `Location` pointing at
`/v2/<key>/<name>/blobs/<d>`.

**REQ-OCI-013 [MVP]** *(OCI spec; error path confirmed)* - When a client sends
`POST /v2/<key>/<name>/blobs/uploads/` with no body, the system shall open an upload session:
`202`, `Location` (session URL) and `Docker-Upload-UUID`. When the client then sends
`PUT <Location>?digest=<d>` with the whole blob as body, the system shall answer `201` with
`Docker-Content-Digest: <d>`.

**REQ-OCI-014 [MVP] (confirmed)** - When a client streams a blob in chunks with
`PATCH <Location>` (`Content-Type: application/octet-stream`, `Content-Range: <start>-<end>`),
the system shall answer each chunk with `202`, a new `Location` and `Range: 0-<last byte
received>`. A `GET <Location>` shall answer `204` with the same `Range` and
`Docker-Upload-UUID`. A closing `PUT <Location>?digest=<d>` with an empty body shall answer
`201` with `Docker-Content-Digest: <d>`, and the blob shall then be readable.

**REQ-OCI-015 [MVP] (confirmed)** - When the bytes of a finished upload do not hash to the
`digest` the client gave, the system shall answer `400` with code `BLOB_UPLOAD_INVALID` or
`DIGEST_INVALID` and shall not make a blob available under that digest.

**REQ-OCI-016 [MVP] (confirmed)** - When a client asks to mount a blob from another image with
`POST /v2/<key>/<name>/blobs/uploads/?mount=<d>&from=<other name>`, the system shall answer
either `201` (mounted, with `Docker-Content-Digest`) or `202` with a fresh upload session the
client can fall back to. The original always answers `202`.

### Blob read

**REQ-OCI-017 [MVP] (confirmed)** - When a client sends `HEAD` or `GET`
`/v2/<key>/<name>/blobs/<d>` for a stored blob, the system shall answer `200` with
`Content-Length`, `Docker-Content-Digest: <d>` and `Content-Type: application/octet-stream`.
The `GET` body shall be the exact bytes that were uploaded, served either directly or after
redirects the client follows.

**REQ-OCI-018 [MVP] (confirmed)** - When a blob `GET` carries `Range: bytes=<a>-<b>`, the
system shall answer `206` with `Content-Range: bytes <a>-<b>/<total>` and only those bytes,
and shall advertise `Accept-Ranges: bytes`.

**REQ-OCI-019 [MVP] (confirmed)** - When a client asks for a blob digest the image does not
have, the system shall answer `404` with code `BLOB_UNKNOWN`.

### Manifests

**REQ-OCI-020 [MVP] (confirmed)** - When a client sends
`PUT /v2/<key>/<name>/manifests/<tag>` with `Content-Type` set to the manifest's media type
(`application/vnd.oci.image.manifest.v1+json`,
`application/vnd.docker.distribution.manifest.v2+json`,
`application/vnd.oci.image.index.v1+json` or
`application/vnd.docker.distribution.manifest.list.v2+json`), and every blob it references is
present, the system shall answer `201` with `Docker-Content-Digest` equal to the sha256 of the
request body and a `Location` header. Pushing the same manifest under another tag shall also
answer `201` and create that tag.

**REQ-OCI-021 [MVP] (confirmed)** - When the reference in a manifest `PUT` is a digest equal to
the sha256 of the body, the system shall store the manifest without creating a tag and answer
`201`.

**REQ-OCI-022 [LATER]** *(OCI spec; not observed on original)* - When the reference in a manifest
`PUT` is a digest that does not match the body, the system shall answer `400` with code
`DIGEST_INVALID` and store nothing. Not observed on original: it answered `201` on 2026-11-20
and again on 2026-11-21, and stored the manifest under the wrong digest. Re-tagged from [MVP]
by original-validation (rule: requirements the original does not do become [LATER]); the test
is a SKIP until this is promoted back. It is still an integrity hole the clone should not copy,
so see open question 3 - promoting it back to [MVP] as a deliberate departure is recommended.

**REQ-OCI-023 [MVP] (confirmed)** - When a manifest `PUT` references a blob that is not
present, or the body is not valid JSON, the system shall answer `400` with code
`MANIFEST_INVALID`.

**REQ-OCI-024 [MVP] (confirmed)** - When a client sends `GET` or `HEAD`
`/v2/<key>/<name>/manifests/<ref>` (tag or digest) with an `Accept` header that lists the
stored media type, the system shall answer `200` with `Content-Type` equal to the stored media
type, `Docker-Content-Digest` equal to the sha256 of the stored bytes, and `Content-Length`.
The `GET` body shall be byte-identical to what was pushed.

**REQ-OCI-025 [MVP] (confirmed)** - When the `Accept` header of a manifest request does not
list the stored media type, the system shall not convert between OCI and Docker schema 2.
Instead it shall answer `404` with code `MANIFEST_UNKNOWN`, as the original does. (Behaviour
with no `Accept` header at all is open question 2.)

**REQ-OCI-026 [MVP] (confirmed)** - When a client asks for an unknown tag or digest, the
system shall answer `404` with code `MANIFEST_UNKNOWN`. For a tag listing of an image that
does not exist, it shall answer `404` with code `NAME_UNKNOWN`.

**REQ-OCI-027 [MVP] (confirmed)** - When an image index (multi-arch) is pushed together with
its child manifests (e.g. `skopeo copy --all`), the system shall serve the index byte-identical
under its tag and digest and serve each child manifest by digest, so a client can choose a
platform (e.g. `--override-arch arm64 --override-os linux`) and get the matching child.
(`skopeo inspect` then reports the index digest as `Digest` and the child's `Architecture`.)

### Discovery

**REQ-OCI-028 [MVP] (confirmed)** - When a client sends `GET /v2/<key>/<name>/tags/list`, the
system shall answer `200` with `{"name":"<name>","tags":[...]}`, with the tags in lexical order.
With `?n=<k>` it shall return at most `k` tags and, when more exist, a header
`Link: </v2/<key>/<name>/tags/list?last=<last tag>&n=<k>>; rel="next"`. With `?last=<t>` it
shall return only tags that sort after `t`.

**REQ-OCI-029 [MVP] (confirmed)** - When a client sends
`GET /artifactory/api/docker/<key>/v2/_catalog`, the system shall answer `200` with
`{"repositories":[<image names in key>]}`, sorted, and support `n`/`last` with a `Link` header
in the same way. (On the original, `GET /v2/_catalog` on the bare host answers `200` with an
empty body. The MVP may do the same or list across repos; this is not tested.)

### Delete

**REQ-OCI-030 [MVP] (confirmed)** - When a client with delete permission sends
`DELETE /v2/<key>/<name>/manifests/<tag>`, the system shall answer `202` and remove the tag,
so it disappears from the tag list. Other tags that point at the same digest shall stay.

**REQ-OCI-031 [MVP] (confirmed)** - When a client sends
`DELETE /v2/<key>/<name>/manifests/<digest>`, the system shall answer `202` and remove that
manifest and every tag that points at it. A later `GET` by any of those tags shall answer
`404`.

**REQ-OCI-032 [MVP] (confirmed)** - When an admin sends
`DELETE /artifactory/api/docker/<key>/v2/delete` with JSON
`{"dockerRepository":"<name>","tag":"<tag>"}` for a tag holding an image index, the system
shall answer `200` and remove the tag folder (index and children) from storage.

**REQ-OCI-033 [MVP]** *(docs)* - When an admin sends `DELETE /artifactory/<key>/<name>/<tag>`
(the generic delete on the tag folder), the system shall remove the tag (`204` or `200`) so it
disappears from the tag list. A tag that does not exist gives `404` (confirmed).

### Referrers (OCI 1.1)

**REQ-OCI-034 [MVP] (confirmed)** - When a manifest with a `subject` descriptor is pushed by
digest, the system shall answer `201` with header `OCI-Subject: <subject digest>`.

**REQ-OCI-035 [MVP] (confirmed)** - When a client sends
`GET /v2/<key>/<name>/referrers/<digest>`, the system shall answer `200` with
`Content-Type: application/vnd.oci.image.index.v1+json` and an image index whose `manifests`
list one descriptor (`mediaType`, `digest`, `size`, `artifactType`) per stored manifest whose
`subject` is that digest. With `?artifactType=<t>` it shall keep only matching entries and set
`OCI-Filters-Applied: artifactType`. For a digest nobody refers to, it shall answer `200` with
an empty `manifests` list.

### Artifacts and Helm

**REQ-OCI-036 [MVP] (confirmed)** - When a manifest whose `config.mediaType` is not an image
config (e.g. `application/vnd.cncf.helm.config.v1+json` with a layer of type
`application/vnd.cncf.helm.chart.content.v1.tar+gzip`) is pushed to a `docker`, `oci` or
`helmoci` repo, the system shall accept it (`201`), serve it back unchanged, and record the
config media type in the `oci.artifact.type` property.

**REQ-OCI-037 [MVP] (confirmed)** - When `helm registry login`
succeeds and `helm push <chart>.tgz oci://<host>/<key>` runs against a `helmoci` (or `oci`)
repo, the system shall store the chart as `<key>/<chart name>:<chart version>`. A later
`helm pull oci://<host>/<key>/<chart name> --version <v>` shall return the same `.tgz`.

### Storage view and metadata

**REQ-OCI-038 [MVP] (confirmed)** - When an image `<name>:<tag>` is pushed to a local repo,
the system shall expose it through the storage API (`GET /artifactory/api/storage/<key>/<name>?list&deep=1`)
as a folder `<name>/<tag>/` holding `manifest.json` (or `list.manifest.json` for an index) and
one file `sha256__<hex>` per referenced blob, config included. Manifests pushed by digest
appear under `<name>/sha256:<hex>/`. Upload temp files may appear under `<name>/_uploads/`.

**REQ-OCI-039 [MVP] (confirmed)** - When an image manifest is stored, the system shall set
these properties on its `manifest.json`: `docker.repoName` (image name), `docker.manifest`
(tag), `docker.manifest.digest`, `docker.manifest.type` (media type), `sha256` (hex of the
manifest), `docker.os` and `docker.architecture` from the image config, and one
`docker.label.<key>` per config label.

### Virtual repositories

**REQ-OCI-040 [MVP] (confirmed)** - When a client pulls `<host>/<virtual>/<name>:<tag>`, the
system shall resolve it from the first member repo (in configured order) that has the tag.
Tag lists through the virtual shall be the union of the members' tags.

**REQ-OCI-041 [MVP] (confirmed)** - When a client pushes to a virtual container repo that has
`defaultDeploymentRepo` set, the system shall store the image in that member only. Without a
default deployment repo, the push shall be refused (see `spec/repos.md`).

### Promotion

**REQ-OCI-042 [MVP] (confirmed)** - When an admin sends `POST /artifactory/api/docker/<src>/v2/promote`
with JSON `{"targetRepo":"<dst>","dockerRepository":"<name>","tag":"<t>","targetTag":"<t2>","copy":true}`,
the system shall answer `200` and make `<name>:<t2>` available in `<dst>` while `<src>` keeps
`<name>:<t>`. With `"copy":false` the source tag shall be moved away *(docs)*. An unknown
`targetRepo` gives `400`.

### Real clients

**REQ-OCI-043 [MVP] (confirmed)** - When podman builds an image and pushes it with
`podman push <host>/<key>/<name>:<tag>` (both `-f v2s2` and `-f oci`), the system shall accept
it. After the local copy is removed, `podman pull` of the same reference shall return an
image with the same image ID.

**REQ-OCI-044 [MVP] (confirmed)** - When skopeo copies an OCI-layout image to
`docker://<host>/<key>/<name>:<tag>`, the system shall keep the manifest digest, so that
`skopeo inspect` reports the digest of the source manifest.

**REQ-OCI-045 [MVP] (confirmed)** - When `jf docker push <host>/<key>/<name>:<tag>
--build-name=<b> --build-number=<n>` runs and the build is published with `jf rt bp`, the
system shall store the image and record a build-info module with `type` `"docker"` and
`id` `"<name>:<tag>"`. A later `jf docker pull` shall succeed.

### LATER

- **REQ-OCI-046 [LATER]** - Final chunk in the closing `PUT` of a chunked upload. The OCI spec
  allows `PUT <Location>?digest=` with the last bytes as body after one or more `PATCH`es; the
  original computes the digest over the `PUT` body only and answers `400`.
- **REQ-OCI-047 [LATER]** - `DELETE <upload Location>` cancels a session (`204`); the original
  answers `405`.
- **REQ-OCI-048 [LATER]** - Name and tag validation per the OCI grammar (lower-case name
  components, tag `[A-Za-z0-9_][A-Za-z0-9._-]{0,127}`): `400 NAME_INVALID`/`TAG_INVALID`. The
  original accepted an upper-case name and the tag `-bad!tag`.
- **REQ-OCI-049 [LATER]** - Token scopes enforced per repository/action. The original's token
  carried the user's full rights whatever `scope` was asked for.
- **REQ-OCI-050 [LATER]** - `maxUniqueTags`/`dockerTagRetention` enforcement (FIFO removal of
  the oldest tag, keeping overwritten revisions under `sha256:` names). Not observed on the
  original with three pushes of one digest under `maxUniqueTags: 2`.
- **REQ-OCI-051 [LATER]** - `resolveDockerTagsByTimestamp` on virtual repos (newest local tag
  wins over member order).
- **REQ-OCI-052 [LATER]** - Strict tag overwrite: overwriting an existing tag needs
  delete/overwrite permission.
- **REQ-OCI-053 [LATER]** - Subdomain (`<key>.<host>`) and port-per-repo access methods.
- **REQ-OCI-054 [LATER]** - Schema 1 down-conversion when no `Accept` is sent (the original
  returns `application/vnd.docker.distribution.manifest.v1+prettyjws` for a schema 2 image).
- **REQ-OCI-055 [LATER]** - `POST /artifactory/api/docker/<key>/v2/parentManifests` (find the
  indexes that include a manifest).
- **REQ-OCI-056 [LATER]** - Remote container repos (docker.io, quay.io, other registries with
  upstream credentials and `enableTokenAuthentication`); see `spec/proxy.md`.
- **REQ-OCI-057 [LATER]** - Anonymous pull when anonymous access is enabled globally.

## Testability

Every [MVP] requirement has a black-box test except:

- **REQ-OCI-009** skips unless `EP_NONADMIN_USER`/`EP_NONADMIN_PASSWORD` name a user without
  deploy rights on new repos. Granting rights is left to `spec/security.md`.
- **REQ-OCI-016** can only check the two allowed outcomes; it cannot prove that a `201`
  mount avoided copying bytes.
- **REQ-OCI-037** needs `helm` 3.8+ on the runner. **REQ-OCI-043** needs podman with a working
  machine. **REQ-OCI-045** needs `jf` plus a docker daemon.

Suite run against the original on 2026-11-20 (`results/oci-original.tap`): 43 pass, 1 skip
(REQ-OCI-009, no non-admin account), 1 fail (REQ-OCI-022, the deliberate departure above).
REQ-OCI-022 has since been re-tagged [LATER] and its test is now a SKIP.

## Open questions

1. **Licence check.** As for npm and repos, `check-original.sh` will skip the hosted original,
   because `/api/system/licenses` answers `400` there even though the registry fully works.
2. **No `Accept` header.** For an OCI manifest the original answers `404`; for a Docker schema 2
   manifest it down-converts to schema 1. We suggest the MVP returns the stored manifest as-is
   when `Accept` is absent or `*/*` (as most registries do). That needs a decision.
3. **Digest-mismatch PUT (REQ-OCI-022).** We chose to follow the OCI spec rather than the
   original, but original-validation re-tagged it [LATER] because the original does not do it.
   Decide whether to promote it back to [MVP] as a deliberate, tested departure.
4. **`/v2/_catalog` on the host.** Empty on the original. Should the MVP list images across all
   readable repos, or keep the per-repo API path only?
5. **Upload Location format.** The original's session IDs end in `.patch` and its manifest-PUT
   `Location` points at `/blobs/uploads/<digest>`, which looks like a bug. Clients ignore it.
   We specify only that `Location` is present.
6. **Brute-force lockout.** Should the MVP copy the short lockout after repeated `401`s? It
   affects clients that probe anonymously first (every OCI client does).
