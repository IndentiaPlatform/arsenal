# Terraform (infrastructure as code) - behaviour specification

Infrastructure-as-code users manage the artifact platform with Terraform: repositories, users,
groups, permission targets, scoped access tokens, and the policies and watches of the scanning
service. This file specifies what a Terraform provider for our product must do, and what the
server must offer so that the existing published providers work against it unchanged.

Sources, written in our own words:
- the **published provider schemas** of `registry.terraform.io/jfrog/artifactory` 12.11.14 and
  `registry.terraform.io/jfrog/xray` 3.1.13, read with `terraform providers schema -json` in a
  scratch directory (2026-11-20), plus `jfrog/artifactory` 11.9.2 for permission targets (see
  REQ-TF-008). No provider source code was read. Resource names, attribute
  names, block names and nesting below come from that schema.
- black-box runs of `conformance/tests/terraform.sh` with Terraform 1.5.7 against the hosted
  reference instance (`EP_ORIG_URL`) on 2026-11-20, which observed the REST side effects.

## Evidence and confidence

- *(observed)*: seen end to end on the original with the published `jfrog/artifactory`
  provider: apply, REST read-back, empty second plan, in-place update, destroy.
- *(schema)*: the attribute or block exists in the published schema; the behaviour was not
  observed on the original.
- The published providers authenticate only with `access_token` (or OIDC / mTLS); they have no
  username/password option. Unless `EP_TOKEN` is set, the tests mint a short-lived
  admin-scoped platform token from `EP_USER`/`EP_PASSWORD` and revoke it at cleanup:
  first `POST /access/api/v1/tokens` with Basic auth; when that is refused (the hosted original
  answers `401` "Unsupported authentication method Basic" on `/access`), through a web-UI
  session (`POST /ui/api/v1/ui/auth/login`) and the UI's proxy of the same endpoint
  (`POST /ui/api/v1/access/api/v1/tokens`); last, the legacy
  `POST /artifactory/api/security/token`. A legacy token (audience `jfrt@...`) is accepted on
  `/artifactory/api/...` but refused (`401`) on `/access/api/...` and `/xray/api/...` on the
  original; tests that need those SKIP if only such a token could be obtained.

## Purpose

A platform team must be able to declare its whole artifact platform in `.tf` files, review a
plan, apply it, re-apply without churn, adopt objects created by hand, notice drift, and tear
everything down again. Two providers must work:

1. **Compatibility**: the unmodified published providers `jfrog/artifactory` and `jfrog/xray`,
   pointed at our product's base URL. This is a server-side requirement: our REST APIs must
   behave as these providers expect.
2. **Our own provider** `registry.terraform.io/indentia/arsenal`: one provider, resource type
   prefix `arsenal_` for every resource (repositories, security and scanning), and otherwise the
   same resource names and attributes as the published providers, so a migration is a
   search-and-replace of the prefix plus `terraform state replace-provider`.

## Terms

- **AF / XR prefix**: `artifactory_` and `xray_` for the published providers; `arsenal_` for
  both in our provider. Below, `<AF>_local_generic_repository` means
  `artifactory_local_generic_repository` or `arsenal_local_generic_repository`.
- **no-op plan**: `terraform plan -detailed-exitcode` exits `0` and the JSON plan
  (`terraform show -json`) contains no resource change other than `no-op` / `read`.
- **in-place update**: a resource change whose actions are exactly `["update"]` (not
  `["delete","create"]`).
- **lifecycle check**: create (plan shows `create`, apply succeeds, object visible over REST
  with the declared values), read (no-op plan), update in place (plan shows only `update`,
  apply succeeds, REST shows the new values, then a no-op plan), destroy (apply succeeds, state
  empty, REST answers `404`/`400` for the object).

## Scope

**In (MVP)**

| Kind | Resource types (AF/XR prefix) |
|------|-------------------------------|
| local repos | `<AF>_local_{maven,npm,pypi,generic}_repository`, `<AF>_local_docker_v2_repository` |
| remote repos | `<AF>_remote_{maven,npm,pypi,docker,generic}_repository` |
| virtual repos | `<AF>_virtual_{maven,npm,pypi,docker,generic}_repository` |
| users | `<AF>_user` (also `<AF>_managed_user`, `<AF>_unmanaged_user` share its attributes) |
| groups | `<AF>_group` |
| permission targets | `<AF>_permission_target` |
| scoped tokens | `<AF>_scoped_token` |
| scanning | `<XR>_security_policy`, `<XR>_license_policy`, `<XR>_watch` |

Lifecycle: create, read/refresh, update in place, import, destroy, drift detection.

**Out / LATER**: every other resource type in the published schemas (webhooks, LDAP settings,
cleanup/archive policies, operational-risk and curation policies, `platform_*`, other package
types, `docker_v1`), data sources, federated repositories, projects (`project_key`,
`project_environments` are accepted but projects are not specified here).

## Provider configuration

The provider block has `url` (base URL, without `/artifactory`) and `access_token` (sensitive).
The published schema also has `api_key` (deprecated), `oidc_provider_name`,
`tfc_credential_tag_name`, client-certificate attributes and, for xray,
`skip_xray_version_check`.

## Requirements

### Provider and authentication

**REQ-TF-016 [MVP]** If the configured `access_token` is not valid, then `terraform apply`
shall fail with a non-zero exit code and an authentication error (`401`/unauthorized in the
diagnostic), and the system shall create nothing *(observed)*.

**REQ-TF-019 [MVP]** The system shall accept on `/artifactory/api/...`, `/access/api/...` and
`/xray/api/...` the same bearer access token, so that one `access_token` configures
repositories, security objects, tokens and scanning objects. *(Observed with an admin-scoped platform token; the original refuses a legacy
Artifactory-scoped token on `/access` and `/xray`.)* Covered by REQ-TF-006 and REQ-TF-009..012,
which use one token for both providers.

**REQ-TF-020 [MVP]** Our provider `indentia/arsenal` shall expose every MVP resource type with
prefix `arsenal_` and the same attribute and block names, nesting, required/optional/computed
and sensitive flags as the published schema versions named above, and shall be configured
with `url` and `access_token`. Tested by running the whole area with `TF_PROVIDER=arsenal`.

### Repositories

For each package type below, one configuration declares a local repository, a remote
repository, and a virtual repository whose `repositories` lists the other two.

**REQ-TF-001 [MVP]** Maven: when the user applies `<AF>_local_maven_repository`,
`<AF>_remote_maven_repository` (`url`) and `<AF>_virtual_maven_repository` (`repositories`),
the system shall create them with `rclass` local/remote/virtual, `packageType` `maven`, the
declared `description`, `url` and member list, and the lifecycle check shall pass, with a
`description` change planned and applied as an in-place update of all three *(observed)*.

**REQ-TF-002 [MVP]** npm: as REQ-TF-001 with the `npm` resource types *(observed)*.

**REQ-TF-003 [MVP]** PyPI: as REQ-TF-001 with the `pypi` resource types; the remote also
carries `pypi_registry_url` *(observed)*.

**REQ-TF-004 [MVP]** Docker: as REQ-TF-001 with `<AF>_local_docker_v2_repository`,
`<AF>_remote_docker_repository` and `<AF>_virtual_docker_repository`, `packageType` `docker`
*(observed)*.

**REQ-TF-005 [MVP]** Generic: as REQ-TF-001 with the `generic` resource types *(observed)*.

**REQ-TF-017 [MVP]** When the `key` of a repository resource changes, the plan shall show a
replacement (`delete+create`), and after apply the old key shall be gone and the new one
present *(observed)*.

### Users, groups, permission targets

**REQ-TF-006 [MVP]** When the user applies `<AF>_user` with `name`, `email`, `password`,
`admin`, `disable_ui_access` and `groups`, the system shall create the user with those values
(`GET /artifactory/api/security/users/<name>` shows `email`, `admin`, `disableUIAccess`), the
password shall authenticate and never appear in plan/apply output, a second plan shall be
empty, a change of `email` and `disable_ui_access` shall be an in-place update, and destroy
shall delete the user *(observed; the published provider manages users through the token
service's `/access/api/v2/users`, so it needs a platform token, see Evidence)*.

**REQ-TF-007 [MVP]** When the user applies `<AF>_group` with `name`, `description`,
`auto_join` and `users_names`, the system shall create the group, a second plan shall be
empty, changing `description` and adding a member shall be one in-place update visible in
`GET /artifactory/api/security/groups/<name>?includeUsers=true` (`userNames`), and destroy
shall delete it *(observed)*.

**REQ-TF-008 [MVP]** When the user applies `<AF>_permission_target` with a `repo` block
(`repositories`, `includes_pattern`, `excludes_pattern`, `actions { users {name, permissions}
groups {name, permissions} }`), the system shall create the v2 permission target
(`GET /artifactory/api/v2/security/permissions/<name>` shows the repositories, patterns and
per-user/per-group actions), a second plan shall be empty, changing permissions and patterns
shall be one in-place update, and destroy shall delete it *(observed with
`jfrog/artifactory` 11.9.2: provider 12.x refuses to create this resource client-side with
"deprecated. Use platform_permission instead" before any request is sent; the 11.9.2 and
12.11.14 schemas of `artifactory_permission_target` and `artifactory_group` are identical
apart from descriptions. Our provider shall create it without such a refusal.)*

### Scoped access tokens

**REQ-TF-009 [MVP]** When the user applies `<AF>_scoped_token` with `username`, `scopes`,
`expires_in` and `description`, the system shall issue a token through the token service; the
computed `access_token` (sensitive) shall authenticate on `/artifactory/api/repositories`,
the token list `GET /access/api/v1/tokens`, read with the issued token, shall contain the resource's `id` as `token_id`
with subject `.../users/<username>` and the declared `description`, a second plan shall be
empty, and destroy shall revoke it so that the token is no longer listed *(observed; the
original does not serve `GET /access/api/v1/tokens/<id>`, it answers `404` for a live token,
an admin token lists only its own tokens, and only refreshable tokens are listed, so the test
reads the owner's list and declares `refreshable = true`)*.

**REQ-TF-024 [LATER]** When a scoped token has been revoked by `terraform destroy`, the system
shall refuse it with `401` on `/artifactory`, `/access` and `/xray` within 60 seconds.
*Not observed on original:* a token revoked through the token service (by the provider or by
`DELETE /access/api/v1/tokens/<id>`) kept authenticating on all three for at least 300 s
(2026-11-20). The test SKIPs unless `TF_EXPECT_REVOCATION=1`. Our product should enforce it;
it is LATER only because the original gives no reference behaviour.

**REQ-TF-021 [LATER]** Changing any token attribute shall replace the token (tokens are
immutable); the schema marks the issuing attributes as configuration-only *(schema)*.

### Scanning: policies and watches

**REQ-TF-010 [MVP]** When the user applies `<XR>_security_policy` (`name`, `type` =
`security`, `description`, one `rule` with `name`, `priority`, `criteria { min_severity }` and
`actions { fail_build, block_download { active, unscanned } }`), the system shall create the
policy (`GET /xray/api/v2/policies/<name>`), a second plan shall be empty, changing
`min_severity`, `fail_build` and `description` shall be one in-place update, and destroy shall
delete it *(observed; the original omits `false` booleans such as `fail_build` from the
read-back, so an absent value counts as `false`)*.

**REQ-TF-011 [MVP]** As REQ-TF-010 for `<XR>_license_policy` (`type` = `license`,
`criteria { banned_licenses, allow_unknown }`), with a change of `banned_licenses` as the
in-place update *(observed)*.

**REQ-TF-012 [MVP]** When the user applies `<XR>_watch` with `name`, `description`, `active`,
a `watch_resource` (`type` = `repository`, `bin_mgr_id`, `name`, `repo_type`) referencing a
repository managed in the same configuration, and an `assigned_policy` (`name`, `type`)
referencing a policy in the same configuration, the system shall create the watch
(`GET /xray/api/v2/watches/<name>` shows the resource and the policy), a second plan shall be
empty, changing `description` and `active` shall be one in-place update, and destroy shall
delete the watch, the policy and the repository in dependency order *(observed; `active`
= `false` is omitted from the read-back, absent counts as `false`)*.

### Import

**REQ-TF-013 [MVP]** When a repository, a group and a permission target exist (created over
REST) and the user runs `terraform import <address> <id>` with the object's key/name as
`<id>`, the system shall return enough state that the next plan is empty; the objects shall
keep their pre-existing configuration (not be recreated), and destroy shall remove them
*(observed)*.

**REQ-TF-023 [MVP]** When a user exists (created over REST) and is imported with
`terraform import <AF>_user.<name> <name>`, the next plan shall contain no create or delete
(an in-place update caused by the write-only password is allowed); after one apply the plan
shall be empty, the user's password shall still authenticate, and destroy shall delete the
user *(observed)*.

**REQ-TF-022 [LATER]** Import of `<XR>_security_policy`, `<XR>_license_policy` and
`<XR>_watch` by name *(schema; not observed on original)*.

### Drift detection and refresh

**REQ-TF-014 [MVP]** When a managed attribute is changed out of band (REST
`POST /artifactory/api/repositories/<key>` with a new `description`), the next plan shall
show an in-place update displaying the drifted value, and apply shall restore the declared
value *(observed)*.

**REQ-TF-015 [MVP]** When a managed repository or group is deleted out of band, refresh shall
drop it from state without error and the plan shall show `create` for it; apply shall
recreate it *(observed)*.

### Secrets

**REQ-TF-018 [MVP]** The system shall not reveal secret attributes: plan and apply output
shall not contain the clear value of a remote repository's `password` (for
`<AF>_user.password` see REQ-TF-006), and `GET /artifactory/api/repositories/<key>` shall not return the remote password
in clear; the remote's `username` shall read back as declared, and a second plan shall be
empty despite the password being write-only on the server *(observed)*.

## Testability

`conformance/tests/terraform.sh`, one test per REQ above (except 019-022; REQ-TF-024 SKIPs unless `TF_EXPECT_REVOCATION=1`). Each test:

- creates its own dir with `mktemp` under `$EP_TEST_DIR`, sets `TF_DATA_DIR`,
  `TF_PLUGIN_CACHE_DIR` and `TF_CLI_CONFIG_FILE` inside it, and writes `provider.tf` +
  `main.tf`;
- selects the provider with `TF_PROVIDER`: `jfrog` (default; registry `jfrog/artifactory`
  12.11.14 and `jfrog/xray` 3.1.13, overridable via `TF_JFROG_ARTIFACTORY_VERSION` /
  `TF_JFROG_XRAY_VERSION`) or `arsenal` (CLI config with `dev_overrides` for
  `registry.terraform.io/indentia/arsenal` = `$TF_ARSENAL_BIN_DIR`, no `terraform init`;
  SKIP when `TF_ARSENAL_BIN_DIR` is unset);
- for REQ-TF-008 and REQ-TF-013 (permission targets) with `TF_PROVIDER=jfrog`, pins
  `jfrog/artifactory` to `TF_JFROG_ARTIFACTORY_PERM_VERSION` (default 11.9.2), see REQ-TF-008;
- passes the token as the sensitive variable `ep_token` (`TF_VAR_ep_token`), from `EP_TOKEN` or
  minted from `EP_USER`/`EP_PASSWORD` as described under Evidence (and revoked afterwards);
- checks plans by machine-readable actions (`terraform show -json`), never by text alone;
- names everything with `ep_name` (contains `EP_RUN`), and registers both a `terraform destroy`
  and REST deletes as cleanup.

Run: `EP_URL=... EP_USER=... EP_PASSWORD=... conformance/run.sh --area terraform`.
For our provider add `TF_PROVIDER=arsenal TF_ARSENAL_BIN_DIR=<dir with the provider binary>`.

## Open questions

1. Should our server accept Basic auth on `POST /access/api/v1/tokens`, so that automation can
   mint a platform token from a password without a UI session? The hosted original refuses
   it; self-hosted installs of the original accept it per its documentation.
2. Should `arsenal` also accept `username`/`password` in the provider block? Not in the
   published schema; would ease local use but diverges from "identical attributes".
3. On the original, POST on a user resets omitted flags (see `spec/security.md` open question
   7). The provider always sends the full object, so this is invisible to Terraform users.
