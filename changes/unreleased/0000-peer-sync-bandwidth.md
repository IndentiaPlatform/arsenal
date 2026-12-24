---
section: Added
issues: [#0000]
---
- **A peer's `max_bandwidth_bps` is enforced, and `/metrics` shows the replication backlog** (#0000). The network profile accepted the cap but nothing applied it. It now limits what an instance sends to that peer, in bits per second over all its transfers together; `0` removes it. `ak_peer_sync_tasks` counts pending, running and failed tasks per peer.
