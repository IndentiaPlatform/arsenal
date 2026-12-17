---
section: Added
issues: [#0000]
---
- **`jf atc` mints access tokens through the Artifactory compatibility layer** (#0000). The CLI names the token's subject by the user id from its own token, which was answered `400 User <id> does not exist`. A user id now names that user. A refreshable token minted from a platform access token (`jf atc --refreshable`) is allowed, but its refresh is bound to that platform token: it stops once the source token is revoked or expires. Session JWTs and API tokens still cannot mint a refreshable token for themselves.
