---
section: Added
issues: [#0000]
---
- **Project roles, members, repository shares, environments, LDAP group settings, lifecycle stages and cleanup policies are stored as configuration only** (#0000). The Access and Artifactory APIs that the Terraform `project_*`, `ldap_group_setting`, `lifecycle_stage` and cleanup-policy resources manage now answer and round-trip, so `terraform apply` and a second `plan` succeed. They do not change what anyone may do yet: a project role, member or repository share grants no permission on the native endpoints, LDAP group settings are not used by the native LDAP login, lifecycle stages are not the native promotion policies, and a cleanup policy deletes nothing (its run endpoint answers `501`). Permissions, groups, projects, repository-to-project assignment, LDAP servers and OIDC providers are the native objects and do take effect.
