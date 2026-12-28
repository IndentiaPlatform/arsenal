---
section: Fixed
issues: [#38]
---
- Docker tag listings and exact counts skip cross-repository de-duplication when only one repository contributes tags. Arsenal calculates scan status only for the requested page and its lookahead row (#38).
