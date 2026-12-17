# npm registry - behaviour specification

Clean-room specification of how the original artifact repository serves the npm package
format. Sources: the public documentation mirror (`areas/npm.txt`) and black-box probing of the
reference instance with the stock npm 11.12, pnpm 12.11 and `jf` clients plus curl. The prose is
our own. Only identifiers, paths, header names, JSON field names, status codes and short
server error strings that clients match on are quoted.

## Evidence and confidence

- **Reference instance.** On 2026-11-20 the reference instance at `EP_ORIG_URL` was a hosted
  (SaaS) trial. `GET /artifactory/api/system/licenses` answers `400` with a message saying the
  hosted edition needs no licence, yet npm repositories could be created and fully used.
- **Probes run.** Every requirement marked **(confirmed)** was exercised there on that date.
  The probes used a throw-away local, remote and virtual repo set, and all of it was deleted
  afterwards.
- **Unconfirmed items.** Anything not marked (confirmed) comes from the docs or from the
  public npm registry protocol, which the docs say the product implements and which the npm,
  pnpm and Yarn clients use unmodified. These items are tagged *(npm protocol)* or *(docs)*.
- **Consequence for `check-original.sh`.** That script treats a non-`200` licence answer as
  "unlicensed" and skips. On a hosted original it would therefore skip, even though the npm
  area is fully testable there. See open question 1.

## Purpose

Teams publish private JavaScript packages and install private and public packages through
one registry URL, using the stock npm client (and pnpm, or the `jf` CLI). The repository
serves three roles:

- a local store;
- a caching proxy of `registry.npmjs.org`;
- a virtual aggregate of both.

## Terms

- **local repo** - stores packages published to it.
- **remote repo** - proxies and caches an upstream npm registry. Its cache is addressable as
  the repository `<key>-cache`.
- **virtual repo** - a single URL that merges an ordered list of member repos (local or
  remote). It can forward publishes to a `defaultDeploymentRepo`.
- **packument** - the per-package metadata document (all versions and dist-tags).
- **registry base** - `$EP_URL/artifactory/api/npm/<repoKey>/`. The trailing slash matters,
  because npm matches credentials to a registry by URL prefix.

## Scope

**In (MVP)**

- npm local, remote and virtual repositories, created through the generic repository API.
- The registry endpoints the npm client needs: publish, packument (full and abbreviated),
  tarball download, dist-tags, unpublish, whoami, legacy login and search.
- Scoped packages (`@scope/name`), in both the `%2f`-encoded and the raw-slash form.
- Authentication by Basic auth (`_auth`), by bearer token (`_authToken`), and through the
  `/api/npm/auth` helper.
- Storage of tarballs at the conventional npm path, with the `npm.name` and `npm.version`
  properties set.
- Deploying a raw `.tgz` with a plain HTTP PUT and having it indexed.
- Rejecting a publish over an existing version.
- Choosing versions: by default `latest` is the highest SemVer. A virtual repo merges the
  versions of its members and takes custom dist-tags in member order.
- The metadata recalculation endpoint.
- Clients: the npm CLI (>= 9), pnpm, and `jf npm`.

**Out (LATER or never)**

- Owned by other areas:
  - permission targets whose include patterns cover `.npm/<repo>/<pkg>` metadata paths
    (security area);
  - package-scanning and curation hooks (scan area);
  - the UI deploy screen (`spec/ui.md`).
- Advanced npm features:
  - dependency rewrite of external (git/http) dependencies in virtual repos;
  - proxying of `npm audit` / `npm audit fix`;
  - ECDSA signing and `npm audit signatures`.
- Layout and dist-tag policy:
  - strict-layout conversion jobs and the global path-enforcement switch;
  - a publish-date based `latest` and the other dist-tag strategy system properties.
- `GET <base><name>/<version>`: the original answers `404` here, so a clone does not need
  it.
- Yarn-specific behaviour beyond plain HTTP, and FHIR registry remotes.

## Common wire conventions

- **Paths.** Every registry call lives under the registry base. A scoped name appears in
  paths as either `@scope%2fname` (what the npm client sends) or `@scope/name`, and both
  shall be accepted **(confirmed)**.
- **Auth.** Every call accepts HTTP Basic or `Authorization: Bearer <token>`.
  - When anonymous access is off, a call with no credential, or with a wrong one, yields
    `401` with `WWW-Authenticate: Basic realm="Artifactory Realm"` **(confirmed)**.
  - The error message is `Authentication is required` when no credential is sent and
    `Bad Credentials` when the credential is wrong.
- **Error bodies** have the product-wide shape `{"errors":[{"status":<int>,"message":"..."}]}`
  **(confirmed** for 401, 403 and 404).
- **Content types.** Packuments come back as `Content-Type: application/json`, or as
  `application/vnd.npm.install-v1+json` when the client asked for the abbreviated form
  **(confirmed)**.
- **Storage layout (confirmed).**
  - Unscoped tarball: `<repo>/<name>/-/<name>-<ver>.tgz`.
  - Scoped tarball: `<repo>/@scope/name/-/@scope/name-<ver>.tgz`.
  - Metadata: `<repo>/.npm/<name>/package.json` and `<repo>/.npm/<name>/<name>-<ver>.json`.
    These are internal, and clients never fetch them directly.
- **Asynchronous metadata.** Some metadata changes (deploying a raw tarball, unpublishing,
  and on the hosted original even a regular `npm publish`) become visible only after a few seconds. On the original the delay was under 10 s. Tests
  poll for up to 60 s.

## Requirements

### Repositories

**REQ-NPM-001 [MVP] (confirmed)** When an administrator sends
`PUT /artifactory/api/repositories/<key>` with `{"key":..,"rclass":"local","packageType":"npm"}`,
the system shall create an npm local repository and answer `200` (or `201`). Afterwards,
`GET /artifactory/api/repositories/<key>` shall answer `200` with `rclass` = `local` and
`packageType` = `npm`.

**REQ-NPM-002 [MVP] (confirmed)** When an administrator creates an npm remote repository
(`rclass:"remote"`, `url:"https://registry.npmjs.org"`), the system shall serve the upstream
packages at the remote's registry base. `GET <base>is-number` shall answer `200`, and
`npm install <public-pkg>` against that base shall succeed.

**REQ-NPM-003 [MVP] (confirmed)** When a package has been fetched through a remote repository,
the system shall keep a cached copy of the tarball:
`GET /artifactory/api/storage/<key>-cache/<name>/-/<name>-<ver>.tgz` → `200`. The cached file
shall carry the `npm.name` and `npm.version` properties.

**REQ-NPM-004 [MVP] (confirmed)** When a remote or virtual repository returns a packument,
every `versions.<v>.dist.tarball` shall point at that repository's own registry base, not at
the upstream host or at a member repo. This keeps all client downloads going through the
URL the client was configured with.

**REQ-NPM-005 [MVP] (confirmed)** When an administrator creates an npm virtual repository
(`rclass:"virtual"`, `repositories:[...]`), the system shall resolve packages from its members
in list order. One registry base can then serve both a private package from a local member
and a public package from a remote member in a single `npm install`.

### Publish

**REQ-NPM-006 [MVP] (confirmed)** When a client sends `PUT <base><name>` with a JSON document,
the system shall store the tarball, update the packument and answer `200` or `201`, and
`npm publish` shall exit 0. The document contains:

- `name`;
- `versions.<v>`, including `dist.shasum` and, when present, `dist.integrity`;
- `dist-tags`;
- `_attachments.<file>.data`, the base64-encoded tarball.

**REQ-NPM-007 [MVP] (confirmed)** When a scoped package `@scope/name` is published (path segment
`@scope%2fname`), the system shall accept it exactly as it accepts an unscoped one. The
packument shall then be retrievable under both `@scope%2fname` and `@scope/name`, and
`npm install @scope/name` shall succeed.

**REQ-NPM-008 [MVP] (confirmed)** When a virtual repository has `defaultDeploymentRepo` set to
one of its local members and a client publishes to the virtual's registry base, the system
shall store the package in that local member.

**REQ-NPM-009 [MVP] (confirmed)** When a published tarball is larger than 5 MB, the system shall
accept the publish. The docs record a historic defect that rejected such packages. A tarball
of 6 MB was accepted on the original.

**REQ-NPM-010 [MVP] (confirmed)** When a client publishes with no credentials or with a wrong
password, the system shall answer `401` and store nothing, and `npm publish` shall exit
non-zero.

**REQ-NPM-011 [MVP] (confirmed)** When a client publishes a `name@version` that already exists
in the target repository, the system shall refuse with `403`. The error message names the
pre-existing version (`Cannot modify pre-existing version '<v>' ...`), and the stored tarball
stays unchanged. This holds for an administrator too. npm 11 also refuses such a publish
client-side, before sending it, so the test sends the raw PUT.

**REQ-NPM-012 [MVP] (confirmed)** When a `.tgz` whose embedded `package.json` names
`<name>@<ver>` is deployed with a plain `PUT /artifactory/<repo>/<name>/-/<name>-<ver>.tgz`,
the system shall answer `201`. After indexing (asynchronous, seconds), `<ver>` shall appear
in the packument.

**REQ-NPM-013 [LATER]** *(docs)* When strict layout is enabled (the default for new local
repos) and a tarball is deployed to a non-canonical path, the system shall store it without
indexing it. A direct GET of that path still returns the file. The conversion jobs are
`POST /artifactory/api/v1/migrations/npm/repositories/<key>/migrate` and `/resume`.

### Read / install

**REQ-NPM-014 [MVP] (confirmed)** When a client sends `GET <base><name>` for an existing
package, the system shall answer `200` with `application/json`. The body shall hold:

- `name`;
- `versions`, an object keyed by version, each entry with `name`, `version`, `dist.tarball`,
  `dist.shasum` and `dist.integrity`;
- `dist-tags.latest`;
- `time`;
- `_rev`.

When the request carries `Accept: application/vnd.npm.install-v1+json`, the system shall
answer `200` with that content type and at least `name`, `versions`, `dist-tags` and
`modified`.

**REQ-NPM-015 [MVP] (confirmed)** When a client sends `GET` on a `dist.tarball` URL, the system
shall answer `200` with the exact bytes that were published, and their SHA-1 shall equal
`dist.shasum`.

**REQ-NPM-016 [MVP] (confirmed)** When `npm install <name>` runs against a registry base that
holds the package, the client shall exit 0, and `node_modules/<name>/package.json` shall
contain the published version.

**REQ-NPM-017 [MVP] (confirmed)** When a client requests the packument of a package that does
not exist, the system shall answer `404`, and `npm install` shall exit non-zero (`E404`).

**REQ-NPM-018 [LATER]** *(npm protocol)* `GET <base><name>/<version>` (a single version
document). The original answers `404` here, which makes this extra and not a parity
requirement.

**REQ-NPM-019 [MVP] (confirmed)** When the pnpm client installs a package from the registry
base, the install shall succeed. pnpm uses the same endpoints as npm.

**REQ-NPM-020 [MVP] (confirmed)** When a package has been published to a local repo, its
tarball shall be stored at the layout path from "Common wire conventions" and be
downloadable at `GET /artifactory/<repo>/<path>` → `200`. For an unscoped package that path
is `<name>/-/<name>-<ver>.tgz`.

**REQ-NPM-021 [MVP] (confirmed)** When a tarball is stored (published or cached), the system
shall set the properties `npm.name` and `npm.version`. They are visible at
`GET /artifactory/api/storage/<repo>/<path>?properties` → `200` as
`{"properties":{"npm.name":["<name>"],"npm.version":["<ver>"],...}}`. The original also sets
`npm.description`, `npm.disttag`, `npm.keywords` and `sha512`, which are [LATER] for us.

### Versions and dist-tags

**REQ-NPM-022 [MVP] (confirmed)** When several versions exist, the system shall report the
highest SemVer as `dist-tags.latest`, whatever the publish order:

- If `1.0.5` is published after `1.1.0`, `latest` stays at `1.1.0`, even when the publish
  document explicitly sets `latest: 1.0.5`.
- The first version published to a repo becomes `latest`, even when it was published under
  another tag.

**REQ-NPM-023 [MVP] (confirmed)** The system shall manage dist-tags through these calls
(`npm dist-tag add/ls/rm`):

| Call | Body | Answer |
|------|------|--------|
| `PUT <base>-/package/<name>/dist-tags/<tag>` | the JSON string `"<ver>"` | `201` with `{"ok":"created new tag"}`; the tag is set |
| `GET <base>-/package/<name>/dist-tags` | - | `200` with an object mapping tags to versions |
| `DELETE <base>-/package/<name>/dist-tags/<tag>` | - | `200`; the tag is removed |

**REQ-NPM-024 [MVP] (confirmed)** When a client runs `npm install <name>@<tag>`, the client
shall resolve the version the tag points to.

**REQ-NPM-025 [MVP] (confirmed)** When members of a virtual repo hold different versions of the
same package, the virtual packument shall list the union of the versions. Its
`dist-tags.latest` shall be the highest SemVer across all members.

**REQ-NPM-026 [MVP] (confirmed)** When two members of a virtual repo carry the same custom
dist-tag (not `latest`) on different versions, the virtual shall return the value from the
first member in resolution order.

**REQ-NPM-027 [LATER]** *(docs)* System properties that switch `latest` to "most recently
published" and custom tags to a latest-across-members strategy.

### Unpublish

**REQ-NPM-028 [MVP] (confirmed)** When `npm unpublish <name>@<ver> --force` runs, the system
shall remove that version, asynchronously within seconds. The packument shall stop listing
the version while the other versions remain. Every dist-tag that pointed at the removed
version shall be dropped.

The npm client does this in three calls *(npm protocol)*:

1. `GET <base><name>?write=true`
2. `PUT <base><name>/-rev/<rev>`, without that version
3. `DELETE <base><name>/-/<file>/-rev/<rev>`

### Identity and authentication

**REQ-NPM-029 [MVP] (confirmed)** When an authenticated client sends `GET <base>-/whoami`, the
system shall answer `200` with `{"username":"<user>"}`, and `npm whoami` shall print the
user name.

**REQ-NPM-030 [MVP] (confirmed)** When a client sends
`PUT <base>-/user/org.couchdb.user:<user>` with `{"name":"<user>","password":"<pw>"}` (the
legacy `npm login`), the system shall answer `201` with `{"ok":true,"id":..,"token":"<t>"}`,
where `token` is non-empty. Wrong credentials shall yield `401`.

**REQ-NPM-031 [MVP] (confirmed)** When a client presents `Authorization: Bearer <token>`
(an `_authToken` in `.npmrc`) with a token from REQ-NPM-030, the system shall authenticate
it on the registry endpoints: packument, install, whoami and publish.

**REQ-NPM-032 [MVP] (confirmed)** When an authenticated user sends
`GET /artifactory/api/npm/auth`, the system shall answer `200` with
`Content-Type: text/plain;charset=UTF-8`. The body is an `.npmrc` fragment whose
`_auth = <base64 of user:secret>` line authenticates that user. The original hands out an
API key there, not the login password. It sends no `always-auth` or `email` lines, and
clients like `jf` consume the fragment. Our check is that the decoded user part equals the
caller and that the fragment works as `_auth`.

**REQ-NPM-033 [LATER]** `npm login --auth-type=web` (the browser-based login session flow).

### Search and maintenance

**REQ-NPM-034 [MVP] (confirmed)** When a client sends `GET <base>-/v1/search?text=<q>&size=<n>`
(`npm search`), the system shall answer `200` with `{"objects":[{"package":{...}}]}`. Each
`package` object holds `name`, `version`, `description`, `keywords`, `maintainers`, `date`
and `author`. The original sends **no** `total` and no `score`. A freshly published package
shall be found by a substring of its name, after at most a short indexing delay.

**REQ-NPM-035 [MVP] (confirmed)** When an administrator sends
`POST /artifactory/api/npm/<key>/reindex` on a local npm repo, the system shall schedule a
recalculation of the metadata and answer `200` with `text/plain`. The original's message
says the recalculation "is scheduled".

### CLI

**REQ-NPM-036 [MVP] (confirmed)** When `jf npm-config --repo-resolve <r> --repo-deploy <d>` has
been run in a project, and `jf npm publish` and `jf npm install` are then run, the system
shall accept and serve the package exactly as it does for the plain npm client.

### Deferred features

**REQ-NPM-037 [LATER]** Dependency rewrite on virtual repos (`externalDependenciesEnabled`,
`externalDependenciesPatterns`, `externalDependenciesRemoteRepo`).

**REQ-NPM-038 [LATER]** Proxying of `npm audit` / `npm audit fix` on remote and virtual repos
(endpoints under `<base>-/npm/v1/security/...`), with the source configurable by a system
property.

**REQ-NPM-039 [LATER]** ECDSA signing of local repos, `dist.signatures` in the metadata, and
`npm audit signatures` via `<base>-/npm/v1/keys`.

**REQ-NPM-040 [LATER]** Global path enforcement: rejecting uploads whose file name disagrees
with the embedded `package.json`.

**REQ-NPM-041 [LATER]** Publishing and installing with Yarn Classic and Yarn Modern.

**REQ-NPM-042 [LATER]** The remote metadata retrieval cache period, and
`virtualRetrievalCachePeriodSecs` for virtual repos.

**REQ-NPM-044 [LATER] (observed)** After repeated failed authentications from one client, the
original answers `403` for a few seconds, with a message asking the client to retry after a
given number of seconds ("blocked due to recurrent request failures"). This is brute-force
throttling. It is not required for parity, and the tests tolerate it by retrying.

**REQ-NPM-043 [LATER]** The extra tarball properties (`npm.description`, `npm.disttag`,
`npm.keywords`, `sha512`); see REQ-NPM-021.

## Testability

Every [MVP] requirement has a black-box test in `conformance/tests/npm.sh`; the test
`t_npm_<nnn>` covers `REQ-NPM-<nnn>`. Notes:

- REQ-NPM-002/003/004/005 need outbound internet from the target to `registry.npmjs.org`.
  The tests fetch one small, stable package (`is-number@7.0.0`).
- REQ-NPM-012, 025, 026, 028, 031 and 034 poll for up to 60 s, because indexing is asynchronous
  (on the hosted original a packument read right after `npm publish` was observed to answer 404).
  Reads right after a publish (006, 007, 014, 015, 022, 036) also poll. On the hosted original a
  freshly published packument was occasionally not yet visible.
- REQ-NPM-036 retries `jf` for up to 60 s when `jf` reports a freshly created repo as
  missing. On the hosted original, `jf`'s `GET /api/repositories/<key>` check lagged the
  creation by a few seconds.
- REQ-NPM-010 retries its raw requests while the target answers with the REQ-NPM-044
  lockout.
- REQ-NPM-011 sends a raw publish document. npm 11 would refuse the republish locally, so
  `npm publish` alone cannot test the server.
- REQ-NPM-022 uses raw publish documents too. That way the "explicit `latest` on a lower
  version" case reaches the server; npm 11 blocks a lower-version publish without
  `--tag`.
- REQ-NPM-031 takes its token from the legacy-login endpoint. If that endpoint is missing,
  the test fails instead of looking for another token source; the token service belongs to
  the security area.
- Newer npm clients may add a minimum-release-age policy. The test `.npmrc` sets nothing
  for it, because npm 11.12 does not enable one by default.
- No [MVP] requirement is untestable.

## Open questions

1. `check-original.sh` gates on `GET /api/system/licenses` returning `200`. A hosted original
   answers `400` there and still supports npm fully, so the gate wrongly skips. A
   capability probe would be a better gate, for example creating a throw-away npm repo and
   expecting `200`. This change is for the suite-lib owner.
2. Whether a user who has only "deploy" permission (no "delete") gets the same `403` on
   republish. On the original it was observed for an administrator only. The security area
   should cover the permission matrix.
3. Whether the legacy-login token is a scoped access token (revocable through the token API)
   or a reference token. Only its use as a bearer token was confirmed.
4. Search pagination (`from`) and ranking. Only `text` and `size` were exercised.
5. Exact upper bound on the asynchronous indexing delay, including the read-after-write lag
   on the hosted original. Under 10 s was observed; 60 s is
   the test budget.
6. Should the clone sign up for the [LATER] `GET <base><name>/<version>`, given that the
   public npm registry offers it while the original does not?
