---
section: Fixed
issues: [#0000]
---
- **Peer replication delivers to the peer it reports, keeps going past one broken artifact, and drains a backlog faster** (#0000). With more than two instances in the mesh, a task could send its bytes to a better-scored peer and mark the intended one as done. An artifact this instance could not read from its own storage backed off the peer for every other delivery. An unreachable peer left a chunked push claimed for half an hour. The worker also started at most one batch every ten seconds; it now fills a slot as soon as a transfer finishes.
