---
section: Fixed
issues: [#38]
---
- RPM metadata requests release the registry before repairing package metadata. Uploads now report a conflict during a layout change on another node, while resending the current depth remains possible (#38).
