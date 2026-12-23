---
section: Fixed
issues: [#38]
---
- **npm package metadata no longer fails on a malformed stored checksum** (#38). A stored SHA-256 value of odd length, or with a non-ASCII character, crashed the request while the `integrity` field was computed.
