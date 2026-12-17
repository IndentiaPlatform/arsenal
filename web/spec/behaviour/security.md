# Security (authentication, users, groups, permissions, tokens) - behaviour specification

Clean-room specification of how the original artifact repository authenticates callers,
manages users and groups, grants per-repository permissions and issues access tokens. Sources:
the public documentation mirror (`areas/security.txt`) and black-box probing of the reference
instance on 2026-11-20. Everything below is written in our own words; only identifiers, paths,
header names, JSON field names and status codes are quoted.

## Evidence and confidence

- The reference instance at `EP_ORIG_URL` is a hosted (SaaS) trial. `GET
  /artifactory/api/system/licenses` answers `400` ("does not require license"), so
  `check-original.sh` will record `original.SKIPPED`. The security APIs do work, and they work
  without a Pro licence: users, groups, v2 permission targets, generic repositories and the
  legacy token endpoint were all exercised end to end. Anything marked *(observed)* below was
  seen on the wire.
- The platform token service under `/access/api/v1/...` could **not** be exercised. On the
  hosted instance it refuses Basic auth (`401 {"errors":[{"code":"UNAUTHORIZED","message":
  "Unsupported authentication method Basic"}]}`), and tokens from the legacy endpoint are
  refused for having the wrong audience (`"Invalid token, audience"`). Token-service
  requirements therefore come from the docs and are marked *(docs)*. The docs say Basic auth
  for token creation is allowed when the platform enables it; our product enables it.
- Every probe object (`epu*`, `epg*`, `epp*`, `epr*`, `jf*`) was deleted afterwards.

## Purpose

Only authenticated callers may reach content and APIs, and administrators decide who may
read, deploy, annotate, delete or manage what in which repository. Real clients (npm, pip, mvn,
podman, `jf`) must be able to authenticate with a password or with a token, and CI systems need
tokens they can scope, expire and revoke.

## Terms

- **user**: an internal account (`realm: internal`) with a password, an email and an `admin`
  flag.
- **group**: a named set of users. A group with `autoJoin: true` gets every new user that is
  created without an explicit `groups` list.
- **permission target**: a named rule. Its `repo` section binds a set of repositories (keys, or
  the pseudo-keys `ANY`, `ANY LOCAL`, `ANY REMOTE`), `include-patterns` and `exclude-patterns`
  (Ant-style paths, default `**` and none) to `actions` granted per user and per group. The v2
  shape also has optional `build` and `releaseBundle` sections.
- **actions**: `read`, `write` (deploy), `annotate` (set properties), `delete`
  (delete *and overwrite*), `manage` (edit this permission target), `managedXrayMeta`,
  `distribute`.
- **access token**: a bearer credential with a `scope`, an expiry (`expires_in` seconds, `0`
  meaning no expiry), an optional refresh token and an optional short *reference token*.
- **scope**: `applied-permissions/user` (the user's own permissions),
  `applied-permissions/admin`, `applied-permissions/groups:<g1>,<g2>`; the legacy endpoint uses
  `member-of-groups:<g>|*`, optionally prefixed with `api:*`.

## Scope

**In (MVP)**

- HTTP Basic and `Authorization: Bearer` authentication on every `/artifactory` endpoint. The
  anonymous ping stays open.
- The encrypted-password endpoint, whose result can be used as a password.
- User CRUD: `/artifactory/api/security/users[/<name>]`.
- Group CRUD and membership: `/artifactory/api/security/groups[/<name>]`.
- Permission targets v2: `/artifactory/api/v2/security/permissions[/<name>]`, existence
  check, per-user and per-group views.
- Enforcement of `read`, `write`, `annotate` and `delete` on artifact paths, including
  include/exclude patterns, group-derived grants and the `ANY*` pseudo-keys.
- Access tokens: create (Basic or Bearer), use as bearer and as Basic password, refresh,
  reference tokens, list, revoke by id, expiry. Also the legacy
  `/artifactory/api/security/token` creation endpoint, because older clients and scripts call it.
- Refusing API-key creation (that mechanism is retired).
- Clients: curl, `jf rt user-create/users-delete/group-create/group-delete/ptc/ptu/ptdel`,
  and npm as the representative package client using a token.

**Out (LATER or never)**

- The v1 permission API (`/artifactory/api/security/permissions`); see REQ-SECURITY-043.
- Enforcing the `build` and `releaseBundle` sections. They are stored and returned, but not
  enforced.
- `manage` delegation rules (the `manage-user-permission-type` setting) and `managedXrayMeta`
  / `distribute` semantics.
- LDAP, SAML, OIDC/SSO, OpenID Connect identity mappings, SCIM, MFA, access federation.
- Projects and role-based project permissions, project-scoped tokens.
- Password policy, password expiry, account lock-out and the global anonymous-access switch.
  The anonymous user's grants are covered only by REQ-SECURITY-041.
- Revoke by value (`/access/api/v1/tokens/revoke`), the legacy token list and revoke
  endpoints, token audiences other than `*@*`.
- The `X-JFrog-Art-Api` header (API keys).
- Signing keys, certificates, the GPG and trusted-key APIs, and the bootstrap YAML.
- UI screens (see `spec/ui.md`).

## Common wire conventions

- Content and API paths are under `/artifactory/...`. The token service is under
  `/access/api/v1/...`.
- **Error body, content side** *(observed)*: `{"errors":[{"status":<int>,"message":"..."}]}`
  with `Content-Type: application/json`.
- **Error body, token side** *(observed)*: `{"errors":[{"code":"<UPPER_SNAKE>","message":"..."}]}`.
  Clients may rely only on the `errors` array being present.
- **401** carries `WWW-Authenticate: Basic realm="Artifactory Realm"` on `/artifactory`
  paths *(observed)*. This is what makes npm, pip and mvn retry with credentials.
- User and group documents are JSON. The original labels them
  `application/vnd.org.jfrog.artifactory.security.User+json`. Ours shall use a JSON media type,
  either `application/json` or a `+json` vendor type.
- Success bodies of the delete endpoints for users and groups are short plain-text sentences
  *(observed)*. Clients must not parse them.
- Names with spaces in permission-target paths are encoded as `%20` or `+`.

## Requirements

### Authentication

**REQ-SECURITY-001 [MVP]** When any caller, with or without credentials, sends
`GET /artifactory/api/system/ping`, the system shall answer `200` with body `OK`.

**REQ-SECURITY-002 [MVP]** When a request without credentials reaches a protected endpoint
(e.g. `GET /artifactory/api/repositories` or an artifact path the anonymous user may not read),
the system shall answer `401` with `WWW-Authenticate: Basic realm="..."` and the content-side
error body *(observed)*.

**REQ-SECURITY-003 [MVP]** When a request carries HTTP Basic credentials with a wrong
password or an unknown user, the system shall answer `401` with the content-side error body
(observed message `Bad Credentials`) and shall not run the operation.

**REQ-SECURITY-004 [MVP]** When a request carries `Authorization: Bearer <t>` and `<t>` is not
a valid, unexpired, unrevoked token issued by this system, the system shall answer `401`
*(observed)*.

**REQ-SECURITY-005 [MVP]** When an authenticated non-admin user calls an admin-only API
(`GET /artifactory/api/security/users`, `PUT .../users/<n>`), the system shall answer `403`
with the content-side error body *(observed)*. A non-admin `PUT
/artifactory/api/v2/security/permissions/<n>` shall be refused with `403`, or `404` when `<n>`
does not exist. The original answers `404` there, because a non-admin may only edit targets it
manages *(observed)*.

**REQ-SECURITY-006 [MVP]** When an authenticated user sends
`GET /artifactory/api/security/encryptedPassword`, the system shall answer `200` with a
`text/plain` opaque string. Afterwards that string shall work as the user's password in Basic
auth *(observed)*.

### Users

**REQ-SECURITY-007 [MVP]** When an admin sends `PUT /artifactory/api/security/users/<name>`
with JSON `{"email":..,"password":..[,"admin":bool][,"groups":[..]][,"disableUIAccess":bool]
[,"profileUpdatable":bool]}`, the system shall create the user and answer `201` *(observed)*.
The new user shall then authenticate with that password. Sending the same PUT again for an
existing user shall replace it and answer `200` or `201`. The original answered `201`.

**REQ-SECURITY-008 [MVP]** When an admin sends `GET /artifactory/api/security/users/<name>`
for an existing user, the system shall answer `200` with a JSON object that contains at least
`name`, `email`, `admin` (bool), `profileUpdatable`, `disableUIAccess`, `groups` (array of
names; the original leaves it out when the user has no groups, *observed*), `realm` and
`lastLoggedIn` (optional). The password shall never appear. For an unknown
name the answer shall be `404`.

**REQ-SECURITY-009 [MVP]** When a user is created without a `groups` field, the system shall
make it a member of every group whose `autoJoin` is `true` *(observed: new users landed in
`readers`)*.

**REQ-SECURITY-010 [MVP]** When an admin sends a user create with a malformed `email`, the
system shall answer `400` and create nothing *(observed message `invalid email ...`)*.

**REQ-SECURITY-011 [MVP]** When an admin sends `POST /artifactory/api/security/users/<name>`
with a partial JSON document, the system shall update the given fields and answer `200`. For
an unknown user it shall answer `404` *(observed)*. `groups` given here replaces the user's
group set, and `[]` removes the user from every group, autoJoin groups included *(observed)*.
The original resets omitted booleans such as `disableUIAccess` to their defaults
*(observed)*. Ours shall keep omitted fields unchanged (open question 7).

**REQ-SECURITY-012 [MVP]** When an admin sends `GET /artifactory/api/security/users`, the
system shall answer `200` with a JSON array of `{"name","uri","realm"}`. The array shall
include the built-in `anonymous` user *(observed)*.

**REQ-SECURITY-013 [MVP]** When an admin sends `DELETE /artifactory/api/security/users/<name>`,
the system shall remove the user and answer `200`. A later Basic login as that user shall get
`401`, and a repeated DELETE shall get `404` *(observed)*.

### Groups

**REQ-SECURITY-014 [MVP]** When an admin sends `PUT /artifactory/api/security/groups/<name>`
with `{"description":..,"autoJoin":bool[,"adminPrivileges":bool]}`, the system shall create the
group and answer `201` *(observed)*. `GET .../groups/<name>` shall then return `200` with
`name`, `description`, `autoJoin`, `adminPrivileges` and `realm`.
`GET .../groups/<name>?includeUsers=true` shall add `userNames` (array). `GET .../groups`
shall return an array of `{"name","uri"}`.

**REQ-SECURITY-015 [MVP]** When an admin sends `POST /artifactory/api/security/groups/<name>`
with `{"userNames":[..]}`, the system shall add those users to the group and answer `200`.
The users' `groups` arrays and the group's `userNames` shall both show the membership
*(observed)*.

**REQ-SECURITY-016 [MVP]** When an admin sends `DELETE /artifactory/api/security/groups/<name>`,
the system shall remove the group and answer `200`, or `404` if it does not exist
*(observed)*. Permissions that were granted only through that group shall stop applying.

### Permission targets (v2)

**REQ-SECURITY-017 [MVP]** When an admin sends `PUT /artifactory/api/v2/security/permissions/<name>`
with a JSON permission target (`name`, and at least one of `repo`, `build`, `releaseBundle`;
each with `repositories`, optional `include-patterns` (default `["**"]`), optional
`exclude-patterns` (default `[]`) and `actions.users` / `actions.groups`, which map a principal
to an array of actions), the system shall create the target, or replace it when it already
exists, and answer `200` *(observed for create; the docs also allow `201`)*.

**REQ-SECURITY-018 [MVP]** When an existing permission target is replaced with PUT and the
body omits a section (e.g. `build`), the system shall delete that section. When the body omits
a principal, the system shall revoke that principal's grants *(docs)*.

**REQ-SECURITY-019 [MVP]** When an admin sends `POST /artifactory/api/v2/security/permissions/<name>`
with a valid body, the system shall create the target and answer `201`. If a target with that
name already exists it shall answer `409` and change nothing *(observed)*.

**REQ-SECURITY-020 [MVP]** When an admin sends `GET /artifactory/api/v2/security/permissions/<name>`,
the system shall answer `200` with the stored target. Defaults shall be filled in, and each
action list shall hold only the canonical action names. For an unknown name the answer shall be
`404`. `GET /artifactory/api/v2/security/permissions` shall return an array of
`{"name","uri"}` *(observed)*.

**REQ-SECURITY-021 [MVP]** When an admin sends `HEAD /artifactory/api/v2/security/permissions/<name>`,
the system shall answer `200` if the target exists and `404` otherwise, with an empty body
*(observed)*.

**REQ-SECURITY-022 [MVP]** When a permission target body names a repository key that does not
exist (other than `ANY`, `ANY LOCAL`, `ANY REMOTE`), the system shall answer `400` and store
nothing *(observed)*.

**REQ-SECURITY-023 [MVP]** When the `name` in a PUT/POST body differs from `<name>` in the
path, the system shall refuse the request with `409` (the status the original used)
*(observed)*. An unknown action name shall be refused with `400` *(docs: action enumeration;
the original's exact status was not confirmed)*.

**REQ-SECURITY-024 [MVP]** When an admin sends `DELETE /artifactory/api/v2/security/permissions/<name>`,
the system shall remove the target and answer `200`. A repeated DELETE shall answer `404`
*(observed)*. Deleting a target shall not delete the repositories, users or groups it
references.

**REQ-SECURITY-025 [MVP]** When an admin sends
`GET /artifactory/api/v2/security/permissions/users/<user>` (or `.../groups/<group>`), the
system shall answer `200` with an array of the targets that grant that principal something.
Each entry has `name` and per section `actions` as a flat array of that principal's actions,
plus `repositories`, `include-patterns` and `exclude-patterns`. The user view shall include
targets reached through the user's groups *(observed)*.

### Enforcement on content

**REQ-SECURITY-026 [MVP]** When a user holds `read` on a repository path through a permission
target, the system shall serve `GET /artifactory/<repo>/<path>` with `200`. When a user without
any applicable `read` asks for it, the system shall answer `403` *(an open question is whether
`404` should hide existence)*.

**REQ-SECURITY-027 [MVP]** When a user holding `write` deploys with
`PUT /artifactory/<repo>/<path>`, the system shall store the file and answer `201`. The
deployment JSON shall carry `createdBy` = the user's name *(observed)*. Without `write` it shall
answer `403` and store nothing.

**REQ-SECURITY-028 [MVP]** When a path matches one of the target's `exclude-patterns` or none of
its `include-patterns`, the system shall not apply that target's grants to the path. A deploy
there by a user who has `write` only through that target shall get `403` *(observed)*.

**REQ-SECURITY-029 [MVP]** When a user without `delete` sends `DELETE /artifactory/<repo>/<path>`,
or deploys over an existing artifact, the system shall answer `403` and leave the artifact
unchanged. With `delete` the delete shall answer `204` and the overwrite `201` *(observed for
the refusal; the success codes come from the deploy area)*.

**REQ-SECURITY-030 [MVP]** When a user without `annotate` sends
`PUT /artifactory/api/storage/<repo>/<path>?properties=<k>=<v>`, the system shall answer `403`.
With `annotate` it shall answer `204` and store the property *(docs)*.

**REQ-SECURITY-031 [MVP]** When a user is a member of a group that a permission target grants
actions to, the system shall give the user those actions. The user's effective actions shall be
the union of its own grants and its groups' grants over every applicable target *(observed:
group-only read worked)*.

**REQ-SECURITY-032 [MVP]** When a permission target, or a principal's entry in it, is deleted or
replaced, the system shall apply the new rights to the next request, with no restart and no
cache delay beyond a few seconds.

**REQ-SECURITY-033 [MVP]** When a permission target lists `ANY LOCAL` (or `ANY REMOTE`, `ANY`),
the system shall apply it to every local (respectively remote, or every) repository. That
includes repositories created after the target.

### Access tokens

**REQ-SECURITY-034 [MVP]** When an authenticated user sends `POST /access/api/v1/tokens` as
form data or JSON, with fields `username`, `scope` (default `applied-permissions/user`),
`expires_in` (seconds), `refreshable`, `description` and `include_reference_token`, the system
shall answer `200` with JSON `{"token_id","access_token","expires_in","scope","token_type":
"Bearer"[,"refresh_token"][,"reference_token"]}` *(docs)*. Basic credentials shall be accepted
here *(our choice; the hosted original refuses Basic with `401`)*.

**REQ-SECURITY-035 [MVP]** When a request carries a token from REQ-SECURITY-034, either as
`Authorization: Bearer <access_token>` or as the Basic password next to the token's user name,
the system shall authenticate it as the token's subject, limited by the token's scope
*(docs)*. A `reference_token` shall work in both ways too.

**REQ-SECURITY-036 [MVP]** When `expires_in` is not a non-negative integer, the system shall
answer `400` *(docs)*. When a non-admin asks for a token for another `username`, or for
`applied-permissions/admin`, the system shall answer `403` *(docs; observed on the original
with the non-admin authenticated by its own token; the legacy endpoint answered `400` for
another user, observed)*. The `expires_in: 0` refusal for non-admins is REQ-SECURITY-051.

**REQ-SECURITY-037 [MVP]** When a token's expiry has passed, the system shall reject it with
`401` *(docs)*.

**REQ-SECURITY-038 [MVP]** When a caller sends `POST /access/api/v1/tokens` with
`grant_type=refresh_token` and a valid `refresh_token`, as the same user, the system shall
return a new token pair in the shape of REQ-SECURITY-034 *(docs)*. The old refresh token shall
then be unusable.

**REQ-SECURITY-039 [MVP]** When a caller sends `DELETE /access/api/v1/tokens/<token_id>` (or
`/me` for the token in use) for a stored token, the system shall revoke it, answer `200`, and
drop it from the token list. Non-admins may revoke only their own tokens and otherwise get
`403` *(docs)*. `GET /access/api/v1/tokens` shall answer `200` with
`{"tokens":[{"token_id","subject","expiry","issued_at","refreshable","description",
"scope"}..]}`, limited to the caller's own tokens unless the caller is an admin *(docs)*. Only
stored tokens are listed. Refreshable tokens are stored *(observed: a refreshable token for
another user appeared in both the admin's and its owner's list; a non-refreshable one appeared
in neither, and revoking it answered `204`)*. The immediate `401` after a revoke and the `404`
on a repeated revoke are REQ-SECURITY-052.

**REQ-SECURITY-040 [MVP]** When a caller sends `POST /artifactory/api/security/token` (legacy,
form fields `username`, `scope` such as `member-of-groups:<g>` / `member-of-groups:*` /
`api:* member-of-groups:*`, `expires_in`), the system shall answer `200` with
`{"access_token","token_type":"Bearer","expires_in","scope"}` *(observed)*. A
`member-of-groups:<g>` token shall carry only group `<g>`'s permissions: read through `<g>`
succeeds, deploy that only the user itself holds gets `403` *(observed)*. A non-admin asking for
another `username` shall be refused with `400` or `403`.

### Anonymous, API keys, v1

**REQ-SECURITY-041 [MVP]** When a permission target grants `read` to the user `anonymous` and
anonymous access is enabled, the system shall serve that content without credentials. Without
such a grant, anonymous requests shall get `401` per REQ-SECURITY-002 *(docs; the global switch
is not part of this API)*.

**REQ-SECURITY-042 [MVP]** When any caller sends `POST /artifactory/api/security/apiKey` (or
`PUT`), the system shall refuse to create an API key. The original answers `410` with
`{"error":"API Key generation is deprecated, please use reference token"}` *(observed)*.
`GET /artifactory/api/security/apiKey` shall answer `200` with an object that contains no key
(e.g. `{}` or `{"blockCreateApiKey":true}`).

**REQ-SECURITY-043 [LATER]** When an admin uses the v1 permission API
(`GET/PUT/DELETE /artifactory/api/security/permissions/<name>`), the system shall map it onto
the same permission targets as v2. List and read are already served by the original.

**REQ-SECURITY-044 [LATER]** When a user is deleted or its `admin` flag is removed, the system
shall stop honouring that user's existing tokens. *(observed: a legacy token of a deleted user
still answered `200`; we intend to be stricter)*

**REQ-SECURITY-045 [LATER]** Enforce the `build` section on `artifactory-build-info`, and the
`releaseBundle` section.

**REQ-SECURITY-046 [LATER]** `manage` delegation: a user with `manage` on a target may edit only
that target's `actions` and may grant only actions it holds itself, never `manage`. This is the
default `exclude-manage` mode.

**REQ-SECURITY-047 [LATER]** OIDC token exchange for CI identities
(`/access/api/v1/oidc/token`), LDAP, SAML and SCIM user sources.

**REQ-SECURITY-048 [LATER]** Revoke by value (`POST /access/api/v1/tokens/revoke`) for tokens
created with `force_revocable` or `refreshable`.

**REQ-SECURITY-049 [LATER]** Lock out a user after repeated failed logins, and enforce the
password policy (length, classes, expiry).

**REQ-SECURITY-050 [LATER]** Project-scoped permissions and tokens
(`applied-permissions/roles:<project>:<role>`).

**REQ-SECURITY-051 [LATER]** When a non-admin asks `POST /access/api/v1/tokens` for
`expires_in: 0` (no expiry), the system shall answer `403` *(docs; not observed on original:
it answered `200` with a token, probably because of its instance setting for non-expiring
tokens. Moved out of REQ-SECURITY-036)*.

**REQ-SECURITY-052 [LATER]** After a token is revoked, the system shall refuse it with `401` at
once, and a repeated `DELETE /access/api/v1/tokens/<token_id>` shall answer `404` *(docs; not
observed on original: a revoked refreshable token still answered `200`, compare REQ-TF-024, and
the repeated revoke answered `204`. Moved out of REQ-SECURITY-039)*.

## Testability

All MVP requirements have black-box tests in `conformance/tests/security.sh`, with these
caveats:

- **REQ-SECURITY-032**: tested as "takes effect within 10 s", which is the only black-box form
  of the requirement.
- **REQ-SECURITY-034 to 039**: these need the token service. The tests create tokens with Basic
  admin credentials. When the target refuses Basic there (the hosted original does), the tests
  use `EP_TOKEN` (an admin access token) if it is set, and otherwise fail.
  `conformance/check-original.sh` mints one through a web-UI session. In 036 the non-admin calls
  with its own token, which the admin mints for it.
- **REQ-SECURITY-051 and 052** are [LATER]. Their tests SKIP with the "not observed on original"
  reason.
- **REQ-SECURITY-037**: needs a token with `expires_in` of a few seconds. A target that enforces
  a minimum expiry will fail this test, and that minimum is configuration rather than a
  contract.
- **REQ-SECURITY-041**: needs the global anonymous-access switch to be on. The test SKIPs when
  an anonymous read of a granted path still gets `401` and `EP_ANON_ENABLED` is unset.
- **REQ-SECURITY-026**: the test accepts `403` or `404` for "no read" until the open question
  is settled.
- Run against the original on 2026-11-20 (`EP_URL=$EP_ORIG_URL`): REQ-SECURITY-001 to 033,
  040 and 042 passed and 041 SKIPped (anonymous access is off). 034 to 039 failed only because
  the hosted token service refuses Basic and no `EP_TOKEN` was available. `jf rt user-create`
  once failed with a server-side `403` while creating a token, and passed on the rerun.
- The `jf` CLI is the real client for this area. It is used for user, group and
  permission-target create and delete (REQ-SECURITY-007, 013, 014, 016, 017, 024). Package
  clients using a token (npm `_authToken`, pip and podman with a token as the password) are
  tested in their own areas, because they need format repositories. This file checks token use
  with curl.

## Open questions

1. When a user may not read a path, should the answer be `403`, or `404` to hide that the
   artifact exists? The original's answer for an authenticated user without read was not
   probed.
2. Should creating a permission target with PUT answer `200` (as observed) or `201` (as the
   docs allow)? Tests accept both.
3. How large is the allowed clock skew and the minimum `expires_in`? The default maximum token
   lifetime for non-admins is not documented in the mirror.
4. Should we keep the legacy `/artifactory/api/security/token` endpoint after the MVP, or only
   while migration-era scripts still need it?
5. Should deleting a user revoke its tokens (REQ-SECURITY-044)? The original keeps them working
   until they expire.
6. How does the original treat an unknown action name? REQ-SECURITY-023 assumes `400`, and
   the 2026-11-20 run against the original passed with that assumption.
7. Should POST on a user be a true partial update? The original reset `disableUIAccess` to
   `false` when it was omitted. Our spec keeps omitted fields, and the test does not assert
   either behaviour.
8. `jf rt ptc` 2.133 created the target, but with empty `actions`, from a template that
   follows the CLI's documented shape (observed twice). Is this a client bug or a template
   subtlety? The test asserts actions only on the REST-created target.
9. Fresh instances of the original ship an autoJoin group `readers`, and a target `Anything`
   that grants it `read` on `ANY`. Do we ship the same defaults? If we do, every new user can
   read everything. The tests detach users from groups so that they do not depend on this.
