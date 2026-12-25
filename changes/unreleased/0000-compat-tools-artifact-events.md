---
section: Added
issues: [#0000]
---
- **Artifact copy, move, delete and remote-cache events** (#0000). Besides `artifact.deployed`, webhook subscriptions now receive `artifact.copied` and `artifact.moved`, one per item of `POST /artifactory/api/{copy,move}`, carrying the source item plus `source_repo_path` and `target_repo_path`. These events are matched on the source repository, and the copy or move raises no `deployed` or `deleted` of its own. A file delete through `/artifactory/<repo>/<path>` raises `artifact.deleted`. A remote read that fills the remote's cache raises `artifact.cached` with the cached file's `sha256` and size. A remote whose declared URL is the platform's own address is fetched through `AK_COMPAT_SELF_URL`, a non-loopback address of this backend, when that is set. The API still shows the declared URL; without the setting, such a remote is refused as before.
