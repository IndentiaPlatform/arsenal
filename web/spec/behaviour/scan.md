# Scan (vulnerability scanning, policies, watches, violations, download blocking) - behaviour specification

Clean-room specification of the original's **scanning service**: it indexes artifacts stored in
the artifact repository, matches their components against a vulnerability database, evaluates
admin-defined policies through watches, reports violations and can make the repository refuse
downloads of artifacts that break a blocking policy. Sources: the public documentation mirror
(`areas/scan.txt`, plus the neighbouring `security/reference/*.md` API pages) and black-box
probing of the reference instance on 2026-11-20. Everything below is in our own words; only
identifiers, paths, header names, JSON field names and status codes are quoted.

## Evidence and confidence

- The reference instance at `EP_ORIG_URL` is a hosted trial (scanning service `3.159.7`, artifact
  repository `7.178.3`). Unlike most licensed features, the scanning service **was fully
  usable** there. An end-to-end run was done with an npm local repository flagged for indexing,
  `lodash-4.17.15.tgz` (known CVEs), a security policy with a blocking rule and a watch on the
  repository. Marked *(observed)* below.
- Requirements only taken from the docs are marked *(docs)*.
- Every probe object (`epscan-*` repo, policy, watch and ignore rule) was deleted afterwards.
- Observed deviations from the docs are called out inline. Where the two disagree, the observed
  behaviour wins and the test accepts both forms when that is cheap.

## Purpose

Teams want to know which stored packages carry known vulnerabilities, and want the repository
to stop serving the dangerous ones without every consumer running its own scanner. The MVP
gives administrators an API (the same one existing CLI tooling and scripts already call) to:
choose which repositories are scanned, read per-artifact findings, define "what is not
acceptable" (policies), attach that to repositories (watches), list the resulting violations,
record exceptions (ignore rules), and have downloads refused with `403` when a blocking rule is
violated. It also accepts dependency graphs from the CLI's `audit` command so developers can
check a project before they publish it.

## Terms

- **scanning service**: served under `$EP_URL/xray`. All paths below are relative to it unless
  they start with `/artifactory`.
- **binary manager**: the artifact repository instance the scanning service is attached to. Its
  id is `default` for a single-instance install. Artifact paths in summary/graph APIs are
  written `<bin_mgr_id>/<repo>/<path>`, e.g. `default/npm-local/lodash/-/lodash-4.17.15.tgz`.
- **indexed repository**: a repository whose config has `xrayIndex: true`. Only those are scanned.
- **component id**: `<type>://<name>:<version>` such as `npm://lodash:4.17.15`,
  `gav://group:artifact:version`, `pypi://name:version`, `docker://image:tag`. Artifact summaries
  report a short form without the scheme (`lodash:4.17.15`) in `general.component_id`
  *(observed)*.
- **issue**: one finding (a vulnerability, licence or operational-risk item) with `issue_id`,
  `severity` (`Critical`, `High`, `Medium`, `Low`, `Information`, `Unknown`), `issue_type`
  and `cves[]`. The format of `issue_id` is implementation-defined (the original uses
  `XRAY-<n>`). Our product may use its own advisory ids, and tests only rely on CVE ids.
- **policy**: a named, typed (`security`, `license`, `operational_risk`) list of prioritised
  rules. Each rule has `criteria` (what matches) and `actions` (what happens:
  `block_download`, `fail_build`, notifications).
- **watch**: binds resources (repositories, builds, ...) to policies. A violation is created
  when an issue found in a watched resource matches a rule of an assigned policy.
- **violation**: (watch, policy, rule, issue, impacted artifact). It is blocking when the
  matched rule has `block_download.active: true` and no ignore rule covers it.
- **ignore rule**: an exception that suppresses violations by issue/CVE/licence, scoped by
  watch, policy, component, artifact, etc., optionally until `expires_at`.
- **graph scan**: an on-demand scan of a dependency tree sent by a client, which the service
  keeps for a limited time (seven days according to the docs).

## Scope

**In (MVP)**

- Health and version endpoints of the scanning service.
- Per-repository opt-in to indexing (`xrayIndex` on the repository, and the binary-manager
  repository list API). Automatic scanning after deploy, with an on-demand re-scan.
- Scan status, index progress, artifact summary (by path and by checksum), artifact dependency
  graph, and component/CVE lookups.
- **Package types for findings:** npm, Maven and PyPI. These are what the MVP's vulnerability
  data source must cover.
- Security policies (`type: security`) with the `min_severity`, `cvss_range` and
  `vulnerability_ids` criteria and the `block_download.active` and `fail_build` actions. Full
  CRUD, plus assigning a policy to watches.
- Watches v2 on repositories (`type: repository`, and `all-repos`). Full CRUD, plus applying a
  watch to existing content.
- Violations search.
- Download blocking on the artifact repository's content paths, with the effect visible to
  real clients (npm, pip, mvn).
- Ignore rules: create, list, get and delete.
- Graph scan API (`/api/v1/scan/graph`) as used by `jf audit`, with and without a watch.
- Auth: admin via Basic or Bearer. Anonymous access is refused on everything except the
  health endpoints.

**Out (LATER or never)**

- Container image scanning (Docker/OCI manifests, layers, base-image detection, OS packages).
  This is the first LATER item. It needs an OS-package vulnerability feed and layer extraction.
- `jf scan` / `jf docker scan`. These need a vendor indexer binary that the service hands out
  from `GET /api/v1/indexer-resources/download/<os>/<arch>` (66 MB Mach-O on the reference). A
  clean-room product cannot ship that binary. See REQ-SCAN-050.
- Licence and operational-risk policy evaluation. The policy CRUD accepts and stores these types
  so scripts don't break, but the MVP evaluates only `security` rules.
- `block_download.unscanned`, `grace_period_days`, `build_failure_grace_period_in_days`.
- Builds, release bundles, Git repositories as watch resources. Build scans (`/api/v2/ci/build`,
  `/api/v1/build/status`).
- Contextual analysis, exposures/secrets/IaC scanning, malicious-package detection, runtime,
  curation, smart remediation, SBOM export.
- Reports (vulnerabilities, violations, licences, operational risk), the ignored-violations
  listing (`/api/v1/violations/ignored`, which is missing on the reference anyway; see below),
  notifications (mail, webhooks, Jira tickets), projects/`projectKey` scoping, the UI.
- Message-queue internals (RabbitMQ splitting, credential rotation), installer and HA topics
  from the area list. These describe the original's deployment, not its behaviour.

## Common wire conventions

- Error bodies of the scanning service are `{"error":"<text>"}` *(observed)*. Content-side errors
  under `/artifactory` keep the repository's own shape `{"errors":[{"status":N,"message":".."}]}`.
- Request bodies are JSON. A body that does not parse gives `415 {"error":"Failed to parse ..."}`
  on most endpoints *(observed for policies and summary)*. The graph-scan endpoint gives `400`
  instead *(observed)*.
- Missing or wrong credentials give `401 {"error":"Bad Credentials"}` *(observed)*.
- Timestamps are RFC 3339.

## Requirements

### Service

**REQ-SCAN-001 [MVP] (observed)** When any caller, authenticated or not, sends
`GET /xray/api/v1/system/ping`, the system shall answer `200` with `{"status":"pong"}`. Likewise, when any caller sends `GET /xray/api/v1/system/liveness` or
`GET /xray/api/v1/system/readiness`, the system shall answer `200` when healthy (`503` when not).
The body observed is `{"code":"OK"}`. The docs show `{"status":"OK"}`, and we shall send both
keys.

**REQ-SCAN-002 [MVP] (observed)** When any caller sends `GET /xray/api/v1/system/version`, the
system shall answer `200` with `{"xray_version":"<semver>","xray_revision":"<string>"}`. The CLI
reads this before every audit and refuses servers whose version is too old. Our product shall
therefore report a version at least as high as the oldest one the supported `jf` release
accepts. The reference reports `3.159.7`.

**REQ-SCAN-004 [MVP] (observed)** When a request without credentials reaches any non-health
scanning endpoint (e.g. `GET /xray/api/v1/policies`), the system shall answer `401` with
`{"error":"Bad Credentials"}`.

**REQ-SCAN-005 [MVP] (docs)** When a non-admin user without the manage-policies privilege
sends `POST /xray/api/v1/policies`, the system shall answer `403` with
`{"error":"Permission denied"}` and create nothing. (Watches likewise: `403`.)

**REQ-SCAN-006 [MVP] (observed)** When an admin sends `GET /xray/api/v1/binMgr`, the system
shall answer `200` with an array of attached binary managers. Each has `binMgrId` (`default`),
`binMgrUrl`, `version` and `license_valid`.

### Indexing

**REQ-SCAN-010 [MVP] (observed)** When a repository is created or updated through
`/artifactory/api/repositories/<key>` with `"xrayIndex": true`, the system shall store the flag,
return it in `GET /artifactory/api/repositories/<key>`, and list the repository under
`indexed_repos` of `GET /xray/api/v1/binMgr/default/repos`. Repositories without the flag are
listed under `non_indexed_repos`. Each entry is `{"name","type":"local|remote|virtual",
"pkg_type"}`. `pkg_type` uses the original's capitalisation per type (`npm`, `Docker`, `OCI`,
...), so clients should compare it case-insensitively.

**REQ-SCAN-011 [MVP] (docs)** When an admin sends `PUT /xray/api/v1/binMgr/default/repos` with
`{"indexed_repos":[{"name","type"}...]}`, the system shall make exactly that set indexed (it
replaces the set; it does not add to it), set `xrayIndex` accordingly on each repository, and
answer `200 {"info":"..."}`. A body without `indexed_repos` gives `400`.

**REQ-SCAN-012 [MVP] (observed)** When an artifact is deployed into an indexed repository, the
system shall queue it for scanning without any further call. Scan state is visible through
REQ-SCAN-013. On the reference a single npm tarball went from `PENDING` through `SCANNING` to
`DONE` in about 2.5 minutes. Our target is under 60 s, and tests allow `EP_SCAN_TIMEOUT`
(default 600 s).

**REQ-SCAN-013 [MVP] (observed)** When a caller with read access sends
`POST /xray/api/v1/artifact/status` with `{"repo":"<key>","path":"<path in repo>"}`, the system
shall answer `200` with
`{"overall":{"status","time"},"details":{"sca":{..},"contextual_analysis":{..},"exposures":{..},"violations":{..}}}`.
Each `status` is one of `NOT_SUPPORTED`, `NOT_SCANNED`, `PENDING`, `SCANNING`, `DONE`, `PARTIAL`,
`FAILED`. Features that are not built report `NOT_SUPPORTED` (contextual analysis) or
`NOT_SCANNED` (exposures). For an artifact that a watch covers, `overall` is `DONE` only when
`sca` and `violations` are `DONE` *(observed: sca DONE while overall and violations were still
PENDING)*. For an artifact that no watch covers, `violations` stays `NOT_SCANNED` and `overall`
becomes `DONE` once `sca` is `DONE` *(observed on the original)*. Also, when `artifact/status` names an artifact that does not exist
or is not indexed, the system shall answer `404` with `{"error":"artifact at path <repo>/<path> is
not indexed"}` (or "does not exist"). A body without `repo` or `path` gives `400`.

**REQ-SCAN-015 [MVP] (observed)** When an admin sends `POST /xray/api/v1/stats/indexStatus`
with `{"repo_key":"<key>"}`, the system shall answer `200` with integer counters
`{"completed","potential","started"}`. Once the repository's artifacts are scanned,
`completed == potential` *(observed `{"completed":1,"potential":1,"started":0}`)*. A missing
`repo_key` gives `400`.

**REQ-SCAN-016 [MVP] (observed)** When an admin sends `POST /xray/api/v2/index` with
`{"repo_path":"<repo>/<path>"}`, the system shall queue that artifact for re-scan and answer
`200` with `{"sent_to_reindex":{"artifacts":[{"repository","path"}]}}`. Likewise, when an admin sends `POST /xray/api/v1/forceReindex` with
`{"artifactory_id":"default","artifacts":[{"repository","path"}...]}`, the system shall answer
`200` with `sent_to_reindex.artifacts` listing what was queued, and
`failed_send_to_reindex.artifacts[].error` listing what could not be queued. More than 1000
entities give `400` *(docs)*.

### Findings

**REQ-SCAN-020 [MVP] (observed)** When a caller with read access sends
`POST /xray/api/v1/summary/artifact` with `{"paths":["default/<repo>/<path>"]}` for a scanned
artifact, the system shall answer `200` with `{"artifacts":[{"general":{"name","component_id",
"pkg_type","path","sha256"},"issues":[...],"licenses":[...],"operational_risks":[...]}]}`.
`general.path` echoes the requested path, `general.pkg_type` is the capitalised type (`Npm`),
and `sha256` matches the stored file. Each issue carries `issue_id`, `summary`, `description`,
`issue_type` (`security`), `severity`, `provider`, `created`, `cves[{cve,cwe,cvss_v2,cvss_v3}]`
and `impact_path[]` (artifact paths). Each licence carries `name`, `full_name`, `more_info_url[]`
and `components[]` (scheme-qualified component ids). For `lodash-4.17.15.tgz` the issues include
`CVE-2020-8203` (High) and `CVE-2020-28500` (Medium), and the licences include `MIT`.

**REQ-SCAN-021 [MVP] (observed)** When the summary request uses `{"checksums":["<sha256>"]}`
instead of paths, the system shall return the same artifact entry(ies) for every stored
artifact with that checksum.

**REQ-SCAN-022 [MVP] (observed)** When a requested path or checksum is unknown or not scanned,
the system shall still answer `200`, leave it out of `artifacts`, and add
`{"identifier":"<as given>","error":"Artifact doesn't exist or not indexed/cached in Xray"}` to an
`errors` array. The exact wording of the message is not part of the contract. Also, when the summary body is not valid JSON, the system shall
answer `415` with `{"error":"Failed to parse json."}`.

**REQ-SCAN-024 [MVP] (observed)** When a caller sends `POST /xray/api/v1/dependencyGraph/artifact`
with `{"path":"default/<repo>/<path>"}` for a scanned artifact, the system shall answer `200`
with `{"artifact":{"name","path","pkg_type","sha256","component_id"},"components":[...]}`.
`components` lists the nested dependencies found inside the artifact and may be absent for a
leaf package *(observed: absent for lodash)*. An unknown path gives `400` *(docs)*.

**REQ-SCAN-025 [MVP] (observed)** When a caller sends `POST /xray/api/v1/component/searchCvesByComponents`
with `{"components_id":["npm://lodash:4.17.15",...]}`, the system shall answer `200` with one
entry per input: `{"component","cves":[...]}`. An unknown component gives
`{"component","error":"Failed to get component","cves":[]}`; it is not an HTTP error.

**REQ-SCAN-026 [MVP] (observed)** When a caller sends `POST /xray/api/v1/component/searchByCves`
with `{"cves":["CVE-2020-8203"]}`, the system shall answer `200` with
`[{"cve_details":"<cve>","components":[{"name","package_type","version","link"}]}]` listing
affected component versions (e.g. `lodash`/`Npm`/`4.17.15`). A malformed CVE id gives `400`
*(docs)*.

### Policies

**REQ-SCAN-030 [MVP] (observed)** When an admin sends `POST /xray/api/v1/policies` with
`{"name","type","description"?,"rules":[{"name","priority","criteria":{...},"actions":{...}}]}`,
the system shall store the policy and answer `201 {"info":"Policy created successfully"}`. A
second create with the same name gives `409 {"error":"Policy already exists"}`. A missing or
invalid `type`, or missing `rules`, gives `400 {"error":"Found Invalid Policy: ..."}`. A body that
does not parse gives `415`.

**REQ-SCAN-031 [MVP] (observed)** When an admin sends `GET /xray/api/v1/policies/<name>`, the
system shall answer `200` with the stored policy plus `author` (creating user), `created` and
`modified`. It normalises values: `criteria.min_severity` comes back capitalised (`high` →
`High`), and `block_download` is filled out to `{"active","unscanned","grace_period_days":0}`.
An unknown name gives `404 {"error":"Failed to get policy by name <n> : Policy was not found"}`.
`GET /xray/api/v1/policies` answers `200` with an array of the same objects (`[]` when there
are none).

**REQ-SCAN-032 [MVP] (observed)** When an admin sends `PUT /xray/api/v1/policies/<name>` with a
full policy body, the system shall replace the rules and description, update `modified`, and
answer `200 {"info":"Policy edited successfully"}`. Unknown name: `404`. Re-evaluating the
violations of watches that use the policy is REQ-SCAN-078.

**REQ-SCAN-033 [MVP] (observed)** When an admin sends `DELETE /xray/api/v1/policies/<name>`,
the system shall delete it and answer `200 {"info":"Policy <n> was deleted successfully"}`.
While the policy is assigned to a watch the answer is
`400 {"error":"Failed to delete Policy <n> : Policy is assigned to <k> watches"}` and nothing is
deleted. An unknown name gives `404`.

**REQ-SCAN-034 [MVP] (observed)** When an admin sends `POST /xray/api/v1/policies/<name>/assign`
with `{"watches":["w1","w2"]}`, the system shall add the policy to every existing watch and
answer `200` with `{"result":{"<watch>":"<status text>"}}`, one entry per input. Unknown
watches get `"Watch was not found"` and do not make the call fail. An unknown policy gives
`404`.

**REQ-SCAN-035 [MVP] (docs)** A `security` rule shall match an issue when every given
criterion holds: `min_severity` (`critical|high|medium|low|all severities`, case-insensitive),
`cvss_range {from,to}` on the CVSS v3 score, and `vulnerability_ids` (list of CVE or issue ids).
`min_severity` and `cvss_range` are mutually exclusive. A rule without a criterion is invalid
(`400`).

### Watches

**REQ-SCAN-040 [MVP] (observed)** When an admin sends `POST /xray/api/v2/watches` with
`{"general_data":{"name","description"?,"active"},"project_resources":{"resources":[{"type":"repository","bin_mgr_id":"default","name":"<repo>","filters"?:[...]}]},"assigned_policies":[{"name","type"}]}`,
the system shall answer `201 {"info":"Watch has been successfully created"}`. A duplicate name
gives `409 {"error":"Watch already exists"}`, an invalid watch (missing name, unknown policy)
gives `400`, and a body that does not parse gives `415`. Resource type `all-repos` (no `name`)
watches every indexed repository.

**REQ-SCAN-041 [MVP] (observed)** When an admin sends `GET /xray/api/v2/watches/<name>`, the
system shall answer `200` with the watch. `general_data.id` is a generated id, and each
repository resource is completed with `repo_type` (`local|remote`). An unknown name gives
`404 {"error":"Watch was not found"}`. `GET /xray/api/v2/watches` returns an array (`[]` when
there are none). Also, when an admin sends `PUT /xray/api/v2/watches/<name>` with a full
watch body, the system shall replace it and answer `200`. An unknown name gives `404`. An
inactive watch is returned without the `active` key; absent means `false` *(observed: after a
PUT with `"active":false` the GET omitted it, and a PUT with `true` brought it back)*.

**REQ-SCAN-043 [MVP] (observed)** When an admin sends `DELETE /xray/api/v2/watches/<name>`, the
system shall delete the watch and its violations and answer
`200 {"info":"Watch was deleted successfully"}`. An unknown name gives `404`.

**REQ-SCAN-044 [MVP] (observed)** When an admin sends `POST /xray/api/v1/applyWatch` with
`{"watch_names":[..],"date_range":{"start_date","end_date"}}`, the system shall evaluate those
watches against artifacts already scanned in the date range, in the background, and answer
`202 {"info":"..."}`. An unknown watch gives `404`. Afterwards, violations for content that was
scanned before the watch existed shall be visible through REQ-SCAN-045.

### Violations and blocking

**REQ-SCAN-045 [MVP] (observed)** When a caller sends `POST /xray/api/v1/violations` with
`{"filters":{"watch_name"?,"violation_type"?,"min_severity"?,"cve_id"?,"resources"?:{"artifacts":[{"repo","path"}]}},"pagination":{"order_by"?,"direction"?,"limit"?,"offset"?}}`,
the system shall answer `200` with `{"total_violations":N,"violations":[...]}`. Each violation
has `description`, `severity`, `type` (`Security`), `infected_components[]`
(`npm://lodash:4.17.15`), `created`, `watch_name`, `issue_id`, `violation_details_url`,
`impacted_artifacts[]` (`default/<repo>/<path>`) and `extended_information` when available. An
empty filter lists everything the caller may see (`{"total_violations":0,"violations":[]}` on a
fresh system).

**REQ-SCAN-046 [MVP] (observed)** While an artifact has at least one non-ignored violation from
a rule with `actions.block_download.active: true`, when any user (including admin) requests the
file through its content path (`GET /artifactory/<repo>/<path>` or a package API path such as
`/artifactory/api/npm/<repo>/<name>/-/<file>.tgz`), the system shall answer `403` with
`{"errors":[{"status":403,"message":"Artifact download request rejected: <path> was not
downloaded due to the download blocking policy configured in Xray for <repo>."}]}`. Package
metadata (npm packument, Maven `maven-metadata.xml`, PyPI simple index) stays readable
*(observed for npm: packument `200`)*.

**REQ-SCAN-047 [MVP] (observed)** Consequently, `npm install <pkg>@<blocked version>` against
that repository shall fail with npm's `E403`. `pip install` and `mvn dependency:get` of a
blocked file shall fail in the same way (`403` on the file fetch) *(docs: "status code: 403,
reason phrase: Forbidden")*.

**REQ-SCAN-048 [MVP] (docs)** When an artifact has no violation from a blocking rule (no
findings, findings below `min_severity`, or all covered by ignore rules), the system shall
serve it normally. Blocking is decided per artifact, not per repository.

**REQ-SCAN-049 [MVP] (observed)** When a policy rule is changed or deleted, or the watch is
deleted, so that an artifact no longer has a blocking violation, the system shall serve that
artifact again within the scan timeout.

**REQ-SCAN-050 [LATER] (observed)** `GET /xray/api/v1/indexer-resources/download/<os>/<arch>`
serves the client-side indexer that `jf scan` downloads on first use. Without it `jf scan`
cannot run. Out of MVP because we cannot distribute that binary; an alternative indexer would
have to speak the same graph format.

### Ignore rules

**REQ-SCAN-055 [MVP] (observed)** When an admin sends `POST /xray/api/v1/ignore_rules` with
`{"notes","expires_at"?,"ignore_filters":{"vulnerabilities"?,"cves"?,"watches"?,"policies"?,"components"?:[{"name","version"}],"artifacts"?:[{"name","version","path"}]}}`,
the system shall answer `201 {"info":"Successfully added Ignore rule with id: <uuid>"}`. Clients
parse the id out of that text, so the wording up to `id: ` is part of the contract. A body
without any `ignore_filters` gives `400 {"error":"Ignore rule validation failed"}`.

**REQ-SCAN-056 [MVP] (observed)** When an admin sends `GET /xray/api/v1/ignore_rules` (optional
query filters `watch`, `policy`, `cve`, `vulnerability`, `component_name`, `artifact_name`,
`expires_before`, `order_by`, `direction`, `page_num`, `num_of_rows`), the system shall answer
`200 {"data":[{"id","author","created","notes","is_expired","expires_at"?,"ignore_filters"}],"total_count":N}`.
Stored filters are normalised. On the reference, `vulnerabilities:["any"]` also produced
`cves:["any"]`, and an artifact `path` was cut down to its folder (`<repo>/lodash/-/`).
`GET /xray/api/v1/ignore_rules/<id>` returns one rule. Also, when an admin sends `DELETE /xray/api/v1/ignore_rules/<id>`,
the system shall remove the rule and answer `204` with no body. The reference answered `204`
for a second delete of the same id as well, though the docs promise `404` for an unknown id.
Our product answers `404` for ids that never existed and `204` for already-deleted ones.

**REQ-SCAN-058 [LATER] (docs)** While an ignore rule covers a violation, that violation shall
not block downloads and shall not appear in `POST /violations` results. *Not observed on
original: a fresh rule scoped to watch + artifact + `vulnerabilities:any` did not lift the block
within ~1 min (exploration) or within 300 s (validation run). Re-tagged from [MVP]; see open
question 1.*

### Graph scan (CLI `audit`)

**REQ-SCAN-060 [MVP] (observed)** When a caller sends `POST /xray/api/v1/scan/graph` (optional
query `scan_type=dependency`, `watch=<name>` (repeatable), `repo_path=<repo/path>`,
`project=<key>`) with a dependency tree
`{"component_id":"npm://<root>:<ver>","nodes":[{"component_id":"npm://lodash:4.17.15","nodes":[..]}]}`,
the system shall answer `201 {"scan_id":"<uuid>"}`. A body that does not parse gives
`400 {"error":"unable to parse the body"}`.

**REQ-SCAN-061 [MVP] (observed)** When a caller polls `GET /xray/api/v1/scan/graph/<scan_id>`
(query `include_vulnerabilities=true`, `include_licenses=true`), the system shall answer `202`
with `{"scan_id","status":"pending","progress_percentage":N,...}` while running, and `200` when
done. The finished response is `{"scan_id","package_type","component_id","status":"completed",
"top_vuln_severity","vulnerabilities":[...],"licenses":[...]}`. Each vulnerability has
`issue_id`, `severity`, `summary`, `cves[{cve,cvss_v3_score,cvss_v3_vector,cwe[]}]` and
`components:{"<component_id>":{"package_name","package_version","package_type","fixed_versions":["[4.17.21]"],"impact_paths":[[{"component_id"},...]]}}`.
Each licence has `license_key` and `components`. An unknown id gives
`404 {"error":"scan id <id> is not found in system"}`.

**REQ-SCAN-062 [MVP] (observed)** When the graph scan was created with `watch=<w>` (or
`repo_path`), the finished response shall carry `violations` instead of `vulnerabilities`.
Each violation has `issue_id`, `severity`, `type`, `watch_name`,
`policies[{"policy","rule","is_blocking","ignore_rule_id"}]`, `fail_build` and `components`
shaped as in REQ-SCAN-061. `fail_build` is `true` when a matched rule has `actions.fail_build`.

**REQ-SCAN-063 [MVP] (observed)** When `jf audit --npm` (and `--mvn`, `--pip`) runs in a
project against our product, the CLI shall complete and report the project's vulnerable
dependencies (e.g. lodash 4.17.15 → 5 findings, top severity Critical on the reference). The
CLI calls, in order: `GET /api/v1/system/version`, `GET /api/v1/xsc/system/version`,
`GET /api/v1/entitlements/feature/contextual_analysis` (we answer
`{"entitled":false,"feature_id":"contextual_analysis"}`), `POST /api/v1/scan/graph`, then
polls `GET /api/v1/scan/graph/<id>`. The `xsc` endpoint may answer `404`; the CLI then skips
that feature.

**REQ-SCAN-064 [MVP] (docs)** When `jf audit --watches <w>` finds a violation from a rule with
`fail_build: true`, the CLI shall exit with code `3`.

### LATER (summary)

- REQ-SCAN-070 [LATER] `block_download.unscanned`: refuse downloads until the scan is done.
- REQ-SCAN-071 [LATER] grace periods (`grace_period_days`, `build_failure_grace_period_in_days`).
- REQ-SCAN-072 [LATER] licence policies (`allowed_licenses`, `banned_licenses`, `allow_unknown`)
  and operational-risk policies.
- REQ-SCAN-073 [LATER] container image scanning (`docker://` components, manifests, layers).
- REQ-SCAN-074 [LATER] build scanning (`/api/v2/ci/build`, `/api/v1/build/status`) and build or
  release-bundle watch resources.
- REQ-SCAN-075 [LATER] reports API, the ignored-violations listing, notifications.
- REQ-SCAN-076 [LATER] `jf scan` (needs REQ-SCAN-050).
- REQ-SCAN-077 [LATER] `projectKey` scoping on every endpoint.
- REQ-SCAN-078 [LATER] after `PUT /xray/api/v1/policies/<name>`, watches that use the policy
  re-evaluate their existing violations (e.g. raising `min_severity` drops the lower ones).
  *Not observed on original:* in two validation runs, the watch still listed all 5 lodash
  4.17.15 violations 600 s after the rule went from `low` to `critical`. An earlier
  exploratory session had seen 3 drop to 1, which may have needed a re-scan. Moved out of
  REQ-SCAN-032.

## Testability

Black-box tests in `conformance/tests/scan.sh` cover every MVP requirement. Notes:

- **REQ-SCAN-035** is tested by `t_scan_035`: the two `400` cases, case-insensitive
  `min_severity`, and `vulnerability_ids` matching (a listed CVE produces violations only for
  that CVE, an unrelated CVE produces none). `t_scan_035_cvss` tests `cvss_range` matching.
  The CVSS scores of the fixture come from the target's vulnerability database and can change,
  so the test reads them at run time: a `0`-`10` range must produce a violation, then the test
  takes the highest CVSS v3 score in the artifact summary and checks that a range starting
  0.1 above it produces none on a second scan of the same fixture. The `0`-`10` watch also
  covers the second repository and shows the scan was evaluated against watches. If the
  fixture already scores `10.0`, the non-matching half SKIPs.
- Merged requirements keep their original number free (003→001, 014→013, 017→016, 023→022,
  042→041, 057→056), so the gaps in the numbering are intentional.
- The watch PUT part of REQ-SCAN-041 is tested and passed against the original during validation.
- **REQ-SCAN-058** is [LATER]. Its test SKIPs with the "not observed on original" reason.

Fixtures come from the public registries by default and can be overridden with environment
variables:

| env | default |
|-----|---------|
| `EP_SCAN_NPM_TGZ` | `https://registry.npmjs.org/lodash/-/lodash-4.17.15.tgz` |
| `EP_SCAN_MVN_BASE` | `https://repo1.maven.org/maven2` (commons-collections 3.2.1) |
| `EP_SCAN_PYPI_JSON` | `https://pypi.org/pypi` (urllib3 1.24.1 wheel) |
| `EP_SCAN_TIMEOUT` | `600` seconds to wait for a scan or violation |
| `EP_SCAN_BINMGR` | `default` |

If a fixture cannot be fetched, the test SKIPs.

On the hosted original, the run of expected `403`s while a test polls for a block (046, 047, 049,
058) can trigger the short brute-force lockout ("blocked due to recurrent request failures,
please try again in N second(s)"). Every call then answers `401`/`403` for a few seconds, the
Xray management calls included. `lib.sh:http` waits the stated time and resends such a call,
because the target did not process it. Any other `401`/`403` is still returned and asserted
as is.

REQ-SCAN-047 (mvn): the repository under test holds only the fixture, so `mirrorOf=*` alone
would leave Maven unable to load the dependency plugin. The test pre-fetches the plugin from
Maven Central into a read-only `maven.repo.local.tail`. The jar itself must still come from the
blocked repository and fail with `403`. The tests change global state in only one
place: REQ-SCAN-011 replaces the indexed-repository set and restores the original set on
cleanup.

## Open questions

1. **Ignore rules and blocking.** How long does it take on the reference for an ignore rule to
   lift a block? Our observation stopped after about a minute, while the block was still in
   place. Does a rule scoped by `artifacts[].path` match on the folder or on the file? The
   stored value was cut down to the folder.
2. **`pkg_type` spelling.** The capitalisation differs per endpoint (`npm` in repository lists,
   `Npm` in summaries, `npm` in graph scans). We copy it as seen. Clients appear to compare
   case-insensitively, but that is unconfirmed.
3. **Vulnerability data source.** The MVP needs a feed covering npm, Maven and PyPI (e.g. OSV).
   Findings and counts will differ from the reference's own database. Tests therefore only
   check well-known CVEs and minimum severities, never exact counts or `issue_id` values.
4. **Minimum version to report.** What is the lowest `xray_version` the supported `jf` releases
   accept for `audit` and graph scans with watches? We report `3.159.7`, which is safe for now.
5. **Non-admin access.** Which privileges a non-admin needs to read summaries and violations
   ("Read" on the repository versus "Manage Watches") is only described in the docs. 005 tests
   the policy-create refusal only.
6. **Runner note.** The original rejected npm 11.12 with the `_auth=` line that
   `lib.sh:npm_config` writes (`E401`), while `username`/`_password` lines worked against the
   same registry. That needs following up in lib.sh. The npm tests in this file write their own
   `.npmrc` with `username`/`_password`.
