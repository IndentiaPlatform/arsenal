---
section: Fixed
issues: [#38]
---
- Uploads release the registry while writing chunks to storage, so cancellation can finish during a slow write. Concurrent requests for the same chunk are still serialized (#38).
  Failed registry writes release transaction leases before returning, so immediate retries can acquire the same lease (#38).
