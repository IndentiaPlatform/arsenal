---
section: Added
issues: [#0000]
---
- **ECDSA and ED25519 key pairs, primary/secondary key-pair references on repositories, and the remaining Artifactory repository-configuration fields and rules** (#0000). Key pairs accept `RSA`, `GPG`, `ECDSA` and `ED25519`, with the original's texts for create, delete, unknown, duplicate and unsupported types. The list is readable by any authenticated user and never includes private keys. `POST|DELETE /api/v2/repositories/<r>/keyPairs/primary` set and clear the primary reference. ECDSA and ED25519 pairs are stored but not yet used for signing.

  Repository create and update now refuse the reserved keys (`auto-trashcan`, `jfrog-support-bundle`, `release-bundles`, `artifactory-build-info`). They also round-trip the following fields with their defaults:
  - `primaryKeyPairRef`, `secondaryKeyPairRef` and `keyPair`;
  - npm virtual `externalDependencies*` and npm local `enforceLayout`;
  - ansible remote `authUrl` (it requires a password, which is never returned);
  - docker remote `dockerProjectId` and composer remote `vcsGitProvider`;
  - remote `synchronizeProperties`.

  The `jfrog-support-bundle` system repository is created at startup. An ansible remote's offline token (a password with no username) is now kept as bearer upstream authentication instead of being dropped.
