---
section: Fixed
issues: [#0000]
---
- **A peer sync pass now sends only what its sync policy selects** (#0000). The `sync` route and the scheduled `mirror` pass ignored the policy's `artifact_filter`, so a policy that replicates part of a repository queued all of it on the first pass. Uploads ignored the filter's `match_tags`. Both now apply the whole filter. A pass also picks up pushes that ran out of retries, which nothing did before, and runs behind new uploads instead of ahead of them.
