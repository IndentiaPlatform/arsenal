---
section: Added
issues: [#0000]
---
- **Signed download URLs (`POST /artifactory/api/signed/url`)** (#0000). A user with manage permission on a repository can mint a URL `…/artifactory/<repo>/<path>?sig=<token>` that downloads that one path anonymously until it expires (default one day). The token is an HMAC-SHA256 over path, expiry and user, keyed from the JWT secret. It is accepted only for `GET`/`HEAD` of exactly that path, and only while the minting user is active, and the download runs with that user's permissions. A tampered, expired or reused-elsewhere signature answers `403` "Authentication of signed URL failed".
