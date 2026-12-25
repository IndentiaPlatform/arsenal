---
section: Added
issues: [#0000]
---
- **Artifactory admin and user security actions: unlock users, list locked users, change password, password-expiry answers, replication block/unblock, keystore and GPG key reads, and the Access backup refusal** (#0000). Scripts written for Artifactory called these routes and got `501 Not Implemented`.

  `unlockUsers`, `unlockAllUsers` and `lockedUsers` use the native lockout columns. `authorization/changePassword` checks the old password and then applies the native password policy and history. While password expiry is off, the `expirePassword` family answers `400` "Password expiration is not enforced, please enable it first". `checksumReplication` settings are stored. The keystore reports no pairs, and `api/gpg/key/public` answers `404` because there is no platform GPG key. Every route is admin-only, and a non-admin gets `403` "Forbidden". `POST /access/api/v1/system/backup/export` answers `403` as on the original.
