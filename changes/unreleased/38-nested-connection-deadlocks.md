---
section: Fixed
issues: [#38]
---
- **Token refresh, Docker imports and lapsing finding acknowledgements no longer block on their own transaction** (#38). These paths opened a transaction and then asked the pool for a second connection. On the IndentiaDB store the open transaction holds the registry view, so the second request waited until the pool timed out after 10 seconds, and other requests waited with it. Refreshing a session and importing a Docker manifest failed, and a lapsed acknowledgement was never recorded. Naming the repository in a storage quota refusal, and checking the instance storage quota during an upload, had the same fault. All of them now use the transaction they already hold.
