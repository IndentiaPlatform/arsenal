# Maven repositories: behaviour specification

Area: `maven`. Requirement IDs: `REQ-MAVEN-<nnn>`. Conformance tests: `conformance/tests/maven.sh`.

## Sources and evidence

- **Public docs mirror.** The relevant pages are listed in `areas/maven.txt`. The ones that mattered were the Maven repository page, the local, remote and virtual repository pages, the create-repository API reference, the three Maven API references (calculate metadata, calculate index, generate POM) and the `jf mvn` page. This spec restates their behaviour in my own words. It quotes only identifiers, paths, field names and status codes.
- **The original, used black-box** (2026-11-20, version `7.161.26`, `GET /artifactory/api/system/licenses` → `"type":"N/A"`). The instance is **unlicensed**, so no Maven behaviour could be exercised on it:
  - `PUT /artifactory/api/repositories/<key>` → `400`, with an `errors[]` body saying the API needs a licensed edition.
  - `PUT /artifactory/<repo>/<path>` (deploy) → `503`, `errors[0].message` "No license installed!".
  - Anonymous `GET /artifactory/<repo>/<path>` → `401` with `WWW-Authenticate: Basic realm="Artifactory Realm"`. **Confirmed.**
  - `POST /artifactory/api/maven/calculateMetadata/<repo>/<missing>` → `404`, `{"errors":[{"status":404,"message":"Could not find path '<repo>/<path>'"}]}`. **Confirmed.**
  - Every response carries `X-JFrog-Version: Artifactory/<version> <revision>` and `X-Artifactory-Id`. The error envelope is always `{"errors":[{"status":<int>,"message":<string>}]}`. **Confirmed.**
- Everything else rests on the docs. Where the docs only say "rejected" and give no status code, the requirement accepts a small set of 4xx codes and lists the gap under open questions.

## Purpose

The artifact repository has to act as a Maven 2 layout repository that stock Maven clients use without plugins. `mvn deploy` publishes to it. `mvn` resolution (dependency and plugin downloads, including `mirrorOf=*`) reads from it. It generates and serves the `maven-metadata.xml` and checksum files that Maven relies on. Three repository kinds take part:

- **local** repositories, which hold first-party artifacts;
- **remote** repositories, which proxy and cache an upstream such as Maven Central;
- **virtual** repositories, which combine locals and remotes behind one URL. They merge metadata and send deployments to a configured local.

## Scope

**In for the MVP**
- Creating local, remote and virtual repositories of `packageType: "maven"`, including the Maven-specific config fields and their defaults.
- Deploying with HTTP `PUT`, with client checksum headers. Downloading with `GET` and `HEAD`, with checksum headers and checksum sidecar files (`.sha1`, `.md5`, `.sha256`).
- The real `mvn` client: `deploy:deploy-file`, `dependency:get`, and resolution through a virtual repository used as `mirrorOf=*`.
- Server-side `maven-metadata.xml`, at artifact level (version list, `latest`, `release`) and at snapshot-version level (timestamp and build number).
- Snapshot and release handling (`handleReleases`, `handleSnapshots`), unique snapshots, and the POM consistency check with its suppression flag.
- Virtual repositories: resolution order, merged metadata, and `defaultDeploymentRepo`.
- A remote Maven repository that resolves from upstream and keeps a cache in `<key>-cache`.
- Delete, the storage info API, and `POST /api/maven/calculateMetadata`.
- `jf mvn-config` with `jf mvn` resolving and deploying through the system.
- Basic-auth behaviour on Maven paths: 401 for anonymous or bad credentials.

**Out of the MVP** (tagged [LATER] below, or not specified)
- The `non-unique` and `deployer` snapshot behaviours, converting non-unique deploys to unique ones, and `maxUniqueSnapshots` cleanup.
- Remote checksum policies, eager fetching of jars and sources, listing remote artifacts, metadata cache period and zap. The `proxy` area owns the caching details.
- The effect of `pomRepositoryReferencesCleanupPolicy`, `forceMavenAuthentication`, and non-preemptive authentication.
- The Maven index (`POST /api/maven`), POM generation (`POST /api/maven/generatePom`), signing with a key pair, and deploy-by-checksum (`X-Checksum-Deploy`).
- Browsable HTML folder listings, custom repository layouts, Gradle, Ivy and sbt specifics, build-info publishing (the `cli` area owns that), federated repositories, and replication.
- Generic repository CRUD semantics such as key validation, update and listing. The `repos` area owns those; this spec only pins the Maven-specific fields.

## Conventions

- `$AF` = `<base>/artifactory`. "Auth" means HTTP Basic (`Authorization: Basic …`) or a bearer access token, with deploy rights on the repository.
- A GAV path is `<groupId with . replaced by />/<artifactId>/<version>/<artifactId>-<version>[-<classifier>].<ext>`. A snapshot file under unique naming uses `<base>-<yyyyMMdd.HHmmss>-<buildNumber>` in place of `<version>`.
- Every error body uses the shape `{"errors":[{"status":N,"message":"…"}]}`.

## Requirements

### Repository configuration

**REQ-MAVEN-001 [MVP]** When an admin sends `PUT $AF/api/repositories/<key>` with `{"key","rclass":"local","packageType":"maven"}`, the system shall create the repository and answer `200` (or `201`). A later `GET $AF/api/repositories/<key>` shall return `200` with JSON holding `key`, `rclass:"local"` and `packageType:"maven"`. Fields that were left out shall come back with these defaults:
- `handleReleases:true` and `handleSnapshots:true`
- `snapshotVersionBehavior:"unique"`
- `checksumPolicyType:"client-checksums"`
- `suppressPomConsistencyChecks:false`
- `repoLayoutRef:"maven-2-default"`

**REQ-MAVEN-002 [MVP]** When an admin creates a repository with `{"rclass":"remote","packageType":"maven","url":<upstream>}`, the system shall store it. `GET $AF/api/repositories/<key>` shall return `rclass:"remote"`, `packageType:"maven"` and the same `url`. A remote created without `url` shall be rejected with `400`.

**REQ-MAVEN-003 [MVP]** When an admin creates a repository with `{"rclass":"virtual","packageType":"maven","repositories":[…],"defaultDeploymentRepo":<local key>}`, the system shall store it. `GET` shall return:
- `repositories` in the order they were given;
- `defaultDeploymentRepo` as given;
- `pomRepositoryReferencesCleanupPolicy`, which defaults to `"discard_active_reference"` when left out;
- `forceMavenAuthentication`, which defaults to `false`.

### Deploy and download over HTTP

**REQ-MAVEN-004 [MVP]** When an authenticated client sends `PUT $AF/<local>/<gav path>` with a body, the system shall store the bytes and answer `201`. The JSON body shall hold:
- `repo` (the key);
- `path` (starting with `/`, ending with the file path);
- `size` (bytes, as a string or number);
- `checksums.sha1`, `checksums.md5` and `checksums.sha256` (lowercase hex);
- `downloadUri` and `created`.

**REQ-MAVEN-005 [MVP]** When an authenticated client sends `GET $AF/<repo>/<path>` for a stored file, the system shall answer `200` with exactly the deployed bytes. When it sends `HEAD` for the same path, the system shall answer `200` with no body. The `HEAD` response shall carry `Content-Length` equal to the size, plus `X-Checksum-Sha1`, `X-Checksum-Md5` and `X-Checksum-Sha256` holding the file's digests.

**REQ-MAVEN-006 [MVP]** While a repository's checksum is known for a file (always the case under `checksumPolicyType:"server-generated-checksums"`, or when the client supplied a matching checksum), when a client sends `GET` for `<path>.sha1`, `<path>.md5` or `<path>.sha256`, the system shall answer `200` with the lowercase hex digest of `<path>`. Surrounding whitespace is allowed; nothing else.

**REQ-MAVEN-007 [MVP]** When a client deploys with `X-Checksum-Sha1` (or `X-Checksum-Sha256`, or `X-Checksum` for MD5) set to a value that does not match the body, under the `client-checksums` policy, the system shall reject the deploy with `409`. A later `GET` of the path shall not return the rejected content.

**REQ-MAVEN-008 [MVP]** When a release artifact already exists and a user with overwrite rights deploys it again with different bytes, the system shall answer `201`, and later downloads shall return the new bytes.

**REQ-MAVEN-009 [MVP]** When a client sends `GET` for a path that does not exist in the repository, the system shall answer `404` with the error envelope.

### Real Maven client

**REQ-MAVEN-010 [MVP]** When `mvn deploy:deploy-file` runs against `$AF/<local>`, with `-DrepositoryId` matching a `<server>` entry in `settings.xml` that holds the credentials, the build shall succeed. Afterwards the system shall serve these with `200`:
- the jar and the generated `.pom` at their GAV paths;
- their `.sha1` and `.md5` sidecars, matching the files;
- `<g>/<a>/maven-metadata.xml`.

**REQ-MAVEN-011 [MVP]** When `mvn dependency:get` asks for a deployed `g:a:v` from `$AF/<local>`, with credentials, the build shall succeed. The resolved jar shall be byte-identical to what was deployed.

**REQ-MAVEN-012 [MVP]** When release versions of one `g:a` are deployed to a local repository (with `snapshotVersionBehavior` other than `deployer`), the system shall maintain `GET $AF/<local>/<g>/<a>/maven-metadata.xml`, with content type XML and status `200`. The file shall carry `groupId` and `artifactId`, list every deployed version under `versioning/versions/version`, and set `versioning/latest` and `versioning/release` to the highest version. The update may be asynchronous; clients see it within 60 s.

**REQ-MAVEN-013 [MVP]** When `mvn deploy` publishes `<base>-SNAPSHOT` to a local repository with `snapshotVersionBehavior:"unique"`, the system shall store timestamped files. It shall serve `<g>/<a>/<base>-SNAPSHOT/maven-metadata.xml` containing `versioning/snapshot/timestamp` and `versioning/snapshot/buildNumber`. `mvn dependency:get` of `g:a:<base>-SNAPSHOT` shall then resolve the latest deployed bytes.

### Release and snapshot policy, POM consistency

**REQ-MAVEN-014 [MVP]** While a local repository has `handleSnapshots:false`, when a client deploys a file under a `*-SNAPSHOT` version folder, the system shall reject it with a client error (`400`, `403` or `409`) and store nothing. "Store nothing" means `GET $AF/api/storage/<repo>/<path>` answers `404` and the repository root lists no children; a plain `GET` of the path may itself be refused by the policy (the original answers `409`), so it is not the check.

**REQ-MAVEN-015 [MVP]** While a local repository has `handleReleases:false`, when a client deploys a release (non-snapshot) GAV file, the system shall reject it with a client error (`400`, `403` or `409`) and store nothing. "Store nothing" means `GET $AF/api/storage/<repo>/<path>` answers `404` and the repository root lists no children; a plain `GET` of the path may itself be refused by the policy (the original answers `409`), so it is not the check.

**REQ-MAVEN-016 [MVP]** While `suppressPomConsistencyChecks` is `false`, when a client deploys a `.pom` whose `groupId`, `artifactId` or `version` does not match the target path, the system shall reject it with `409`.

**REQ-MAVEN-017 [MVP]** While `suppressPomConsistencyChecks` is `true`, when a client deploys that same mismatched `.pom`, the system shall accept it with `201`.

### Authentication

**REQ-MAVEN-018 [MVP]** When a client without credentials deploys to a Maven repository, the system shall answer `401` with `WWW-Authenticate: Basic realm="…"`. Maven depends on that challenge to resend with credentials.

**REQ-MAVEN-019 [MVP]** When a client sends Basic credentials with a wrong password to any Maven repository path, the system shall answer `401` and shall not serve or store content.

### Storage, delete, metadata maintenance

**REQ-MAVEN-020 [MVP]** When an authenticated client sends `GET $AF/api/storage/<repo>/<path>` for a file, the system shall answer `200` with JSON holding `repo`, `path`, `size`, `downloadUri`, `mimeType` and `checksums.{sha1,md5,sha256}`. The checksums shall equal the file's digests. For a folder, the system shall answer `200` with a `children` array of `{uri, folder}`.

**REQ-MAVEN-021 [MVP]** When an authenticated client sends `DELETE $AF/<repo>/<path>`, for a file or a version folder, the system shall answer `204`. A later `GET` of that path shall answer `404`.

**REQ-MAVEN-022 [MVP]** When a version folder is deleted from a local repository, the system shall remove that version from `<g>/<a>/maven-metadata.xml` within 60 s, and recompute `latest` and `release` over the versions that remain.

**REQ-MAVEN-023 [MVP]** When an admin sends `POST $AF/api/maven/calculateMetadata/<local>/<folder>` (optional query `nonRecursive=true|false`, default recursive), and the folder holds POMs, the system shall answer `200` and (re)generate `maven-metadata.xml` for that subtree. A metadata file deleted beforehand shall be served again.

**REQ-MAVEN-024 [MVP]** When `calculateMetadata` targets a path that does not exist, the system shall answer `404` with the error envelope; the message names the missing `<repo>/<path>`. (Confirmed on the original.)

### Remote and virtual repositories

**REQ-MAVEN-025 [MVP]** When a client requests `GET $AF/<remote>/<gav path>` for a file that exists upstream, the system shall fetch it from `url`, answer `200` with the upstream bytes, and keep a copy. That copy shall be addressable as `GET $AF/api/storage/<remote>-cache/<gav path>` (`200`). A repeat request shall be served from the cache.

**REQ-MAVEN-026 [MVP]** When `mvn` uses a virtual repository as `<mirror><mirrorOf>*</mirrorOf>`, and the virtual repository contains a local repository and a remote repository for Maven Central, the system shall resolve both of these through the single virtual URL:
- plugins and third-party dependencies, which come from the remote;
- first-party artifacts, which come from the local.

**REQ-MAVEN-027 [MVP]** When the same path exists in more than one member of a virtual repository, the system shall serve the file in this order:
1. local members first;
2. then remote caches;
3. then remote upstreams.

Within each group, the member listed first in `repositories` wins.

**REQ-MAVEN-028 [MVP]** When a client requests `<g>/<a>/maven-metadata.xml` through a virtual repository, the system shall return metadata merged across all members. `versions` shall be the union of their versions, and `latest` and `release` shall be computed over that union.

**REQ-MAVEN-029 [MVP]** While a virtual repository has `defaultDeploymentRepo` set, when a client deploys to `$AF/<virtual>/<path>` (including with `mvn deploy`), the system shall store the file in that local repository and answer `201`.

**REQ-MAVEN-030 [MVP]** While a virtual repository has no `defaultDeploymentRepo`, when a client deploys to it, the system shall reject the deploy with a client error (`400`, `403`, `404` or `405`) and store nothing.

### The vendor CLI (jf)

**REQ-MAVEN-031 [MVP]** When `jf mvn-config` is run in a project, with a configured server and resolve and deploy repositories, followed by `jf mvn install`, the build shall resolve through the resolve repository. The project's artifacts (at least the POM) shall be deployed to the deploy repository at their GAV paths.

### Later

**REQ-MAVEN-032 [LATER]** When `snapshotVersionBehavior` is `"non-unique"`, the system shall store snapshots under the `-SNAPSHOT` file name, overwriting the previous one. When it is `"deployer"`, the system shall keep the names exactly as deployed and shall not generate metadata.

**REQ-MAVEN-033 [LATER]** When a non-unique snapshot file name is deployed to a `unique` repository, the system shall rewrite it to a timestamped name and update the snapshot metadata.

**REQ-MAVEN-034 [LATER]** When `maxUniqueSnapshots` is N > 0 and a new unique snapshot of an artifact arrives, the system shall delete the oldest snapshot builds so that at most N remain. A value of `0` means unlimited.

**REQ-MAVEN-035 [LATER]** The remote checksum policy (`remoteRepoChecksumPolicyType`: `generate-if-absent` default, `fail`, `ignore-and-generate`, `pass-thru`) shall decide whether an upstream file whose checksum is missing or wrong gets cached and served.

**REQ-MAVEN-036 [LATER]** When `fetchJarsEagerly` is set and a POM is requested from a remote repository, the system shall fetch the matching jar in the background. When `fetchSourcesEagerly` is set and a jar is requested, it shall fetch the matching `-sources` jar in the background. When `listRemoteFolderItems` is set, remote folders shall be browsable before anything is cached.

**REQ-MAVEN-037 [LATER]** When a POM is served through a virtual repository, the system shall strip `<repositories>`/`<pluginRepositories>` according to `pomRepositoryReferencesCleanupPolicy`:
- `discard_active_reference` strips those in active profiles and at top level;
- `discard_any_reference` strips all of them;
- `nothing` strips none.

**REQ-MAVEN-038 [LATER]** While `forceMavenAuthentication` is `true` on a virtual repository, the system shall answer an anonymous request with `401` and a Basic challenge, even when anonymous read is allowed.

**REQ-MAVEN-039 [LATER]** When an admin sends `POST $AF/api/maven?repos=<k1,k2>&force=0|1`, the system shall build or refresh a Maven index for those repositories and answer `200` (text).

**REQ-MAVEN-040 [LATER]** When an admin sends `POST $AF/api/maven/generatePom/<repo>/<jar path>`, the system shall create a POM next to the archive. It shall take the POM from inside the archive when one is embedded, or write a default POM otherwise.

**REQ-MAVEN-041 [LATER]** When a client sends `PUT` with `X-Checksum-Deploy: true` and `X-Checksum-Sha1`/`X-Checksum-Sha256`, and a blob with that checksum already exists, the system shall link the path to it without a body upload (`201`). If no such blob exists, it shall answer `404`.

**REQ-MAVEN-042 [LATER]** When a client sends `GET` for a folder path ending in `/`, the system shall return a simple browsable listing (HTML) of its children.

**REQ-MAVEN-043 [LATER]** A virtual repository with `keyPair` set shall sign served metadata and artifacts with that key.

## Testability

All 31 [MVP] requirements have a black-box test in `conformance/tests/maven.sh`, as `t_maven_<nnn>`, one for one. Some have caveats:

- **REQ-MAVEN-014, 015 and 030** accept a small set of 4xx codes, because the docs give no exact status code.
- **REQ-MAVEN-012, 022 and 028** poll for up to 60 s, because metadata may be written asynchronously.
- **REQ-MAVEN-025, 026 and 031** need outbound access from the system under test to the upstream. That is `EP_MAVEN_UPSTREAM`, default `https://repo.maven.apache.org/maven2`. They also need `mvn` (and `jf` for 031) on the test host.
- **Deploy-only `mvn` tests (010, 011, 013)** resolve Maven's own plugins from Maven Central directly, so the test host needs internet access, or a pre-filled plugin cache through `EP_MVN_PLUGIN_REPO`.
- **REQ-MAVEN-018** passes whatever the anonymous-read setting is, because anonymous users never get deploy rights by default.

[LATER] requirements have no tests. REQ-MAVEN-038 could only be tested if the suite could toggle global anonymous access, which it deliberately doesn't.

## Open questions

1. What exact status code do deploys get when a policy rejects them (snapshot or release handling, or a virtual repository with no deployment target)? The docs only say "rejected". The original is unlicensed, so this could not be observed.
2. Is a checksum-header mismatch on deploy always `409`, or only for SHA-1? The docs describe `409` for a conflicting client checksum on a sidecar. Applying it to `X-Checksum-*` headers is my inference.
3. Under `client-checksums`, what does `GET <path>.sha1` return when the client never sent a checksum? The docs suggest `404`, but REQ-MAVEN-006 sidesteps this by testing with `server-generated-checksums` or with a matching client checksum. Should the MVP copy that `404`, or always serve the server checksum (simpler, and safe for Maven)?
4. How quickly is metadata recalculated after deploy or delete? The suite allows 60 s. Is a synchronous update acceptable or preferred for the MVP? (Recommendation: synchronous.)
5. Is `size` in the deploy response a string or a number? Clients tolerate both; the tests accept both.
