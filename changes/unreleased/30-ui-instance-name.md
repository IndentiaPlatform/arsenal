---
section: Added
issues: [#30]
---
- **The web UI names the server that answered** (#30). With several instances behind one proxy host name (for example one per site), the header badge, the footer and the tab title now show `instanceName` from `GET /artifactory/api/system/version`: `ARSENAL_INSTANCE_NAME` when set, otherwise the server's host name.
