---
section: Fixed
issues: [#36]
---
- **A config import no longer reports an omitted `cache_ttl_seconds` or `on_upstream_not_found` as a change** (#36). The plan listed the remote repository under `update` on every run although the apply left both settings alone, so a repeated import never came out as unchanged.
