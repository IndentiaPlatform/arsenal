---
section: Fixed
issues: [#38]
---
- **An npm package uploaded with a plain `PUT` carries `shasum` and `integrity`** (#38). `npm publish` stored both checksums, an upload through the generic endpoint did not, so its packument offered clients no SHA-512.
