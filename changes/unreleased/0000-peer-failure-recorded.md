---
section: Fixed
issues: [#0000]
---
- **A failed transfer frees its slot and backs the peer off again** (#0000). On the IndentiaDB store the update after a failed transfer was refused and the error ignored, so an unreachable peer kept every slot it had been given until replication to it stopped, and it was never marked degraded. A replicated pacman package now also carries its file list as a list, and is sent again when its signature arrives after the push.
