# PyPI repositories - behaviour specification

Clean-room specification of how the original artifact repository serves Python packages.
Sources: the public documentation mirror (`areas/pypi.txt`) and black-box probing of the
reference instance on 2026-11-20. The prose is ours. Only identifiers, paths, header names,
JSON field names and status codes are quoted.

## Evidence and confidence

- The reference instance at `EP_ORIG_URL` is a hosted (SaaS) trial. It **is** usable for
  PyPI. `GET /artifactory/api/system/licenses` there returns `400` with a message saying the
  hosted edition needs no licence, and it does not return a licence `type`. Creating pypi
  local, remote and virtual repositories worked (`200`).
- Requirements marked **(observed)** were confirmed on that instance with twine 6, pip 25
  and curl. The rest come from the docs or the public Python packaging standards
  (PEP 503 simple index, PEP 691 JSON index, the legacy upload API used by twine) and are
  marked **(docs)** or **(standard)**.
- Probe repositories were deleted afterwards.

## Purpose

Let teams publish private Python distributions (wheels and sdists) and install private and
public packages through one index URL, using stock `pip`, `twine` and `uv` (and the `jf`
CLI). The repository acts as a local store, as a caching proxy of PyPI, or as a virtual
aggregate of both.

## Terms

- **local repo**: stores distributions uploaded to it.
- **remote repo**: proxies an upstream index and its file host, caching the files it
  downloads in the repository `<key>-cache`.
- **virtual repo**: one index URL that merges an ordered list of members and can forward
  uploads to `defaultDeploymentRepo`.
- **API base**: `$EP_URL/artifactory/api/pypi/<key>`. Uploads go here (no `/simple`).
- **index URL**: `<API base>/simple` (what pip and uv are given).
- **normalized name**: the PEP 503 form of a project name. Lower-case it and collapse each run
  of `-`, `_` and `.` into a single `-`.

## Scope

**In (MVP)**

- pypi local, remote and virtual repositories through the generic repository API, with the
  pypi remote fields `pyPIRegistryUrl` and `pyPIRepositorySuffix`.
- Upload via the legacy multipart upload API (twine, `uv publish`).
- HTML simple index (PEP 503): the root page, project pages, name normalization, relative file
  links with `#sha256=` fragments, and `data-requires-python`.
- File download through the index links and through the plain repository path, with checksum
  headers and `Range` support.
- JSON project API `/pypi/<pkg>/json` and `/pypi/<pkg>/<ver>/json`.
- Storage layout `<name>/<version>/<file>` and the `pypi.*` properties extracted from metadata.
- Plain HTTP `PUT` deploy of a distribution, followed by asynchronous indexing.
- Reindex endpoint. Deleting a version updates the indexes.
- Remote: proxying pypi.org and files.pythonhosted.org, link rewriting, caching.
- Virtual: merging members, latest version across members, deploying through
  `defaultDeploymentRepo`.
- Basic auth (also embedded in the index URL), with `401` and a Basic challenge when it is
  missing or wrong.
- Clients: pip >= 20.2, twine >= 3.3, uv >= 0.8.15, `jf pip`.

**Out (LATER or never)**

- PEP 691 JSON simple index (an opt-in global setting, off by default) and its fallback rules.
- `pip search` (the XML-RPC endpoint, deprecated upstream), and property-search integration.
- The "enforce layout" and "file path name normalization" system properties, which return `403`.
- The reserved paths `packages/**` and `simple/**` (see open question 2).
- Custom registry suffixes, smart remotes (one instance proxying another), PyTorch-style
  upstreams.
- Poetry-specific behaviour, `.netrc` and keyring credentials, `setup.py upload`.
- Access tokens as passwords (the security area owns tokens), and anonymous read access (it
  needs a server-wide switch).
- Package scanning, curation, negative caching and metadata fields beyond those listed here.
- The UI's "PyPI Info" tab and "Set Me Up" (see `spec/ui.md`).

## Common wire conventions

- Auth: HTTP Basic on every endpoint, or credentials embedded in the index URL
  (`https://user:pass@host/...`). A missing or wrong credential yields `401` with
  `WWW-Authenticate: Basic realm="..."` **(observed)**.
- Error bodies use the product-wide shape `{"errors":[{"status":<int>,"message":"..."}]}`,
  `Content-Type: application/json` **(observed for 400 and 404)**.
- Simple-index pages are `Content-Type: text/html`. They carry
  `<meta name="api-version" value="2" />` and one `<a>` per entry **(observed)**.

## Requirements

### Repositories

**REQ-PYPI-001 [MVP]** When an administrator sends `PUT /artifactory/api/repositories/<key>`
with `{"key":..,"rclass":"local","packageType":"pypi"}`, the system shall create a pypi local
repository and answer `200` (or `201`). `GET` on the same path shall then answer `200` with
`rclass`=`local` and `packageType`=`pypi` **(observed)**.

**REQ-PYPI-002 [MVP]** When an administrator creates a pypi remote repository
(`rclass:"remote"`, `url:"https://files.pythonhosted.org"`) without PyPI-specific fields, the
system shall store it and report `pyPIRegistryUrl`=`https://pypi.org` and
`pyPIRepositorySuffix`=`simple` as defaults. A remote without `url` shall be rejected with
`400` **(observed)**.

**REQ-PYPI-003 [MVP]** When an administrator creates a pypi virtual repository with
`repositories:[...]` and `defaultDeploymentRepo`, the system shall answer `200` and report both
fields back unchanged, member order included **(observed)**.

### Upload

**REQ-PYPI-004 [MVP]** When a client sends `POST /artifactory/api/pypi/<key>` as
`multipart/form-data` with `:action=file_upload`, the metadata fields (`name`, `version`,
`filetype`, `metadata_version`, ...) and the file in the `content` part, the system shall store
the file and answer `200`. `twine upload` against the API base shall exit 0 for a wheel and an
sdist **(observed)**.

**REQ-PYPI-005 [MVP]** When a distribution of project `<name>` version `<ver>` is uploaded, the
system shall store it at `<key>/<name>/<ver>/<filename>`, downloadable with
`GET /artifactory/<key>/<name>/<ver>/<filename>` → `200` with the exact uploaded bytes.
`<name>` is the name as given in the metadata **(observed)**.

**REQ-PYPI-006 [MVP]** When a distribution is stored, the system shall attach the properties
`pypi.name`, `pypi.version`, `pypi.summary`, `pypi.normalized.name` and (when declared)
`pypi.requires.python`. They are visible at
`GET /artifactory/api/storage/<key>/<path>?properties` → `200`,
`{"properties":{"pypi.name":["<name>"],"pypi.version":["<ver>"],...}}` **(observed)**.

**REQ-PYPI-007 [MVP]** When an upload arrives without credentials or with a wrong password, the
system shall answer `401` with a Basic challenge and store nothing. `twine upload` shall exit
non-zero **(observed)**. After a burst of failed logins the original temporarily answers `403`
("please try again in N seconds") without processing the request. Such a `403` is a lockout,
not the answer to this requirement, so the test retries until it gets `401` **(observed)**.

**REQ-PYPI-008 [MVP]** When an upload request has no `content` part, the system shall answer
`400` with the error-body shape **(observed)**. (A request without `:action` gave `500` on the
original. We do not copy that. Any 4xx is acceptable.)

**REQ-PYPI-009 [MVP]** When a user with overwrite (delete) rights uploads a file whose name
already exists in the repository, the system shall accept it (`200`) and keep one copy at the
canonical path **(observed for an admin)**.

**REQ-PYPI-010 [MVP]** When a `.whl` or `.tar.gz` is deployed with plain
`PUT /artifactory/<key>/<name>/<ver>/<filename>`, the system shall answer `201`. After
indexing it shall list the file on the project page and set the REQ-PYPI-006 properties. The
docs allow indexing to start up to 60 s after the last upload. The original indexed within
about 5 s **(observed)**.

### Simple index (read)

**REQ-PYPI-011 [MVP]** When a client sends `GET <API base>/simple/`, the system shall answer
`200` `text/html` with one `<a href="<normalized-name>">` per project in the repository
**(observed)**.

**REQ-PYPI-012 [MVP]** When a client sends `GET <API base>/simple` (no trailing slash), the
system shall redirect (`301`/`302`, with `Location` ending in `/simple/`) or serve the root
page directly (`200`) **(observed: 302)**.

**REQ-PYPI-013 [MVP]** When a client sends `GET <API base>/simple/<project>/`, the system shall
answer `200` `text/html` with one `<a>` per stored file, where:
- the text is the file name,
- `href` is a URL relative to the project page that resolves to a downloadable file and ends
  in `#sha256=<hex>` (the file's SHA-256) (the original uses
  `../../<name>/<ver>/<file>#sha256=...`),
- `data-requires-python` holds the HTML-escaped `Requires-Python` when one was declared
  **(observed)**.

A file uploaded moments earlier may be missing from the page for a short time. The page shall
list every stored file within the indexing window (REQ-PYPI-010) **(observed: right after a
wheel+sdist twine upload the original sometimes listed only the wheel; a few seconds later it
listed both)**.

**REQ-PYPI-014 [MVP]** When the `<project>` segment is any spelling with the same normalized
name (case, `-`, `_` and `.` differences), the system shall return the same project page
**(observed)**.

**REQ-PYPI-015 [MVP]** When the project does not exist, `GET <API base>/simple/<project>/`
shall answer `404` **(observed)**.

**REQ-PYPI-016 [MVP]** When a client resolves a project-page `href` and sends `GET` to it, the
system shall answer `200` with the exact file bytes, `Content-Type: application/octet-stream`
(or another binary type), and the headers `X-Checksum-Sha256`, `X-Checksum-Sha1` and
`X-Checksum-Md5` **(observed)**.

**REQ-PYPI-017 [MVP]** When a download request carries `Range: bytes=<a>-<b>`, the system shall
answer `206` with exactly that byte range **(docs, release notes)**.

**REQ-PYPI-018 [MVP]** When a read request (index or file) has no credentials or wrong ones and
anonymous access is off, the system shall answer `401` with a Basic challenge **(observed)**.

### Clients

**REQ-PYPI-019 [MVP]** When `pip install <name>` runs with `--index-url <index URL>` (creds in
the URL), pip shall install the highest version present **(observed)**.

**REQ-PYPI-020 [MVP]** When `pip install '<name>==<ver>'` runs, pip shall install exactly that
version **(observed)**.

**REQ-PYPI-021 [MVP]** When pip asks for a project that exists in no member, pip shall fail with
a non-zero exit **(observed)**.

**REQ-PYPI-022 [MVP]** When `uv pip install` runs against the index URL, it shall install the
package **(docs)**.

**REQ-PYPI-023 [MVP]** When `uv publish --publish-url <API base>` runs with username and password,
the upload shall succeed and the file shall be stored as in REQ-PYPI-005 **(docs)**.

**REQ-PYPI-024 [MVP]** When `jf pip-config --repo-resolve <key>` is followed by
`jf pip install <name>`, the package shall be installed from that repository **(docs)**.

### JSON API

**REQ-PYPI-025 [MVP]** When a client sends `GET <API base>/pypi/<project>/json`, the system shall
answer `200` `application/json` with:
- `info` (at least `name`, `version` = the highest version, `summary`, `requires_python`),
- `urls` (one entry per file of that version: `filename`, `packagetype` `bdist_wheel` or
  `sdist`, `url`, `digests.sha256`, `digests.md5`, `size`).

Unknown projects get `404` **(observed; `releases` was `null` on the original)**.
As with the project page (REQ-PYPI-013), `urls` shall list every file of the latest version
within the indexing window **(observed: right after a wheel+sdist twine upload the original
sometimes listed only the wheel)**.

**REQ-PYPI-026 [MVP]** When a client sends `GET <API base>/pypi/<project>/<ver>/json`, the
system shall answer `200` with `info.version`=`<ver>`. An unknown version gets `404`
**(observed)**.

### Maintenance

**REQ-PYPI-027 [MVP]** When an administrator sends `POST /artifactory/api/pypi/<key>/reindex`
(optionally `?async=1`) for a local repository, the system shall recalculate the indexes and
answer `200` `text/plain`. An unknown repository gets `404` **(observed)**.

**REQ-PYPI-028 [MVP]** When a version folder `DELETE /artifactory/<key>/<name>/<ver>` is removed
(`204`), the system shall drop its files from the project page. The version JSON shall
answer `404` and `info.version` shall fall back to the highest remaining version
**(observed)**.

### Remote repositories

**REQ-PYPI-029 [MVP]** When a remote repository points at `https://files.pythonhosted.org` with
registry `https://pypi.org`, the system shall serve upstream project pages at
`<API base>/simple/<project>/`. `pip install` of a public package through it shall succeed
**(observed)**.

**REQ-PYPI-030 [MVP]** When a remote serves a project page, every file `href` shall resolve to
the repository's own host and path, not to the upstream host, and shall keep the upstream
`#sha256=` fragment **(observed: `../../packages/packages/<hash-path>/<file>`)**.

**REQ-PYPI-031 [MVP]** When a file has been fetched through a remote, the system shall keep a
copy in `<key>-cache`, visible in `GET /artifactory/api/storage/<key>-cache?list&deep=1`.
A second fetch shall return `200` with the same bytes and `X-Checksum-Sha256` **(observed:
the original stores the upstream path without its first `packages/` segment)**.

**REQ-PYPI-032 [MVP]** When a client calls the JSON API (REQ-PYPI-025) on a remote, the system
shall answer `200` with the upstream project's data **(observed)**.

### Virtual repositories

**REQ-PYPI-033 [MVP]** When a virtual repository has a local and a remote member, its index URL
shall serve the private project from the local member and the public project from the remote
member. `pip install` of both through the virtual shall succeed **(observed)**.

**REQ-PYPI-034 [MVP]** When two local members hold different versions of a project, the
virtual project page shall list the union of their files. The virtual JSON `info.version` shall
be the highest version across members **(observed)**.

**REQ-PYPI-035 [MVP]** When a client uploads to a virtual API base whose `defaultDeploymentRepo`
is a local member, the system shall store the file in that member **(observed)**.

### LATER

**REQ-PYPI-036 [LATER]** When the JSON simple-index setting is on and the request sends
`Accept: application/vnd.pypi.simple.v1+json`, the system shall serve PEP 691 JSON. With the
setting off (the default) it falls back to HTML **(observed: HTML returned)**.

**REQ-PYPI-037 [LATER]** `pip search --index <API base>/` on local and virtual repositories
(XML-RPC). Remotes are not supported.

**REQ-PYPI-038 [LATER]** When the enforce-layout property is on, an upload whose path name or
version differs from its metadata shall be refused with `403`. When name normalization is on,
non-normalized file names shall be refused with `403`. Both were off on the original (a
mismatching `PUT` gave `201`).

**REQ-PYPI-039 [LATER]** Deploys under `<key>/packages/**` or `<key>/simple/**` should give
`400` according to the docs (see open question 2).

**REQ-PYPI-040 [LATER]** Custom `pyPIRepositorySuffix` (for example `+simple`) and scoped index
paths such as `<API base>/<org>/<index>/simple`. Also smart remotes that proxy another
instance's `api/pypi/<key>`.

**REQ-PYPI-041 [LATER]** Access tokens as the twine, pip or uv password, and anonymous read
access.

**REQ-PYPI-042 [LATER]** Poetry `publish` and `source add`, with identical wire behaviour.

## Testability

Every MVP requirement has a black-box test in `conformance/tests/pypi.sh`. Some depend on
outside conditions:
- REQ-PYPI-029 to 033 need the system under test and the test host to reach PyPI
  (`EP_PYPI_UPSTREAM`, `EP_PYPI_REGISTRY`, `EP_PYPI_PUBLIC_PKG`).
- REQ-PYPI-022, 023 and 024 skip when `uv` or `jf` is missing.
- REQ-PYPI-009 assumes the test user may overwrite (true for admin).
- Tests call `python3` from `PATH`, which must have `twine` (and `venv`). On macOS a shell alias
  is not enough, because the runner uses non-interactive bash.
- Dry run against the original on 2026-11-20: 35/35 pass. One flaky first run of REQ-PYPI-014
  is described in open question 3.

## Open questions

1. `check-original.sh` will always skip the hosted original. Its licence endpoint answers
   `400`, not `{"type":"N/A"}`, but the repository API works. The check should also accept "the
   pypi repo create succeeds" as proof of a licence. This belongs to the suite-lib owner.
2. The docs say deploys to `<key>/packages/**` and `<key>/simple/**` are refused with `400`,
   but the original accepted both with `201`. Should we follow the docs or the observed
   behaviour? I recommend rejecting them, because they collide with index paths.
3. After an extra raw multipart upload of an sdist with only minimal metadata, that sdist
   (1.0.0) vanished from the local project page and from the virtual index. Its file and
   properties stayed in storage. Is this a re-index side effect or a bug? We should not copy
   it. In a related case, during a full suite run against the original, a project page
   fetched under a different spelling right after a wheel+sdist twine upload listed only the
   wheel. A rerun passed. We specify that indexes become consistent within the
   indexing window, and the tests poll for that.
4. `releases` is `null` in the original's project JSON. pypi.org fills it in. Do we fill it in?
   I recommend filling it in, since more clients work that way.
5. How long may indexing take after a plain `PUT`? The docs allow 60 s and the original took
   about 5 s. The tests wait up to `EP_PYPI_INDEX_WAIT` (default 90 s).
6. Which status should an upload without `:action` get? The original gave `500`. We specify
   4xx.
