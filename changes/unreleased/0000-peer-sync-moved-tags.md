---
section: Fixed
issues: [#0000]
---
- **A container tag that moves is replicated again** (#0000). A tag keeps its row when it is pushed again, and the finished push task of the first image was taken as done, so a peer served the first `:latest` it ever received. Pushing the tag again now sends it again, and a `sync` or scheduled `mirror` pass repairs tags that fell behind before this release.
