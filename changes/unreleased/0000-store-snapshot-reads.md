---
section: Added
issues: [#0000]
---
- **`ARSENAL_STORE_SNAPSHOT_READS=1` answers reads beside a busy store instead of queueing them** (#0000). Every statement outside a transaction waited for the one projection lock, so a slow read held up every other request. With the setting on, a read that finds the lock busy runs on the state last committed at the current IndentiaDB head, on one of up to four read engines, without the lock (read committed). A read that changed state, emitted an event or failed is run again under the lock, so writes and errors behave as before. When its request times out or the client goes away, the read now stops at the next subquery or row with SQLSTATE 57014 instead of holding a read engine and a core until it finishes. Off by default; each read engine keeps its own indexes, which raised the backend's memory on the live instance from about 4.9 GB to 8.4 GB.
