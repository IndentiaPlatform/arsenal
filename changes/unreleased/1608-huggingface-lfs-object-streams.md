---
section: Fixed
issues: [#1608]
---
- **A HuggingFace LFS object upload no longer holds the whole object in memory** (#1608). The compat `PUT` of an LFS object read up to 4 GiB onto the heap to check its SHA-256 against the oid before deploying it. It now streams to the content deploy with the oid as `X-Checksum-Sha256`; the deploy spools the body to disk and refuses it before anything is stored when the digest differs. A mismatch now answers the deploy's `409` instead of `400`. The Nexus Go `HEAD` of a module zip without a `Content-Length` also counts the zip's length frame by frame instead of reading it whole.
