---
section: Security
issues: [#38]
---
- **A permission without any actions no longer makes a private repository visible** (#38). The store compared the empty action list as text, so a grant with no actions counted as a grant in the check that decides who may see a repository. It is now compared as a list, however it was written.
