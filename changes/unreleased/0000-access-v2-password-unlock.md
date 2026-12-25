---
section: Added
issues: [#0000]
---
- **Access v2 password and unlock routes** (#0000). `PUT /access/api/v2/users/<u>/password` sets a new password through the normal update path (policy, history, token invalidation). `POST /access/api/v2/users/<u>/password/expire` answers `400` while `PASSWORD_EXPIRY_DAYS` is off and otherwise forces a password change at the next login. `POST /access/api/v2/users/<u>/unlock` clears a lockout (`404` when the user is not locked); the legacy `POST /artifactory/api/security/unlockUsers/<u>` and `POST /access/api/v1/users/<u>/unlock` always answer `200`. `GET /access/api/v1/config/security/user_lock_policy` reports the lockout and expiry settings.
