---
section: Changed
issues: [#0000]
---
- **Replicating large container images takes little memory and sends a shared layer once** (#0000). The sync worker read each layer into memory and gave it 300 seconds, so a layer of several gigabytes could exhaust memory or never finish, and every tag sent every layer. Layers are now streamed from storage on both sides, an upload ends only when it makes no progress for five minutes, and the worker asks the peer whether it holds a layer before it sends it. Two tags of one image pushed at the same moment, as CI does with a commit tag and `latest`, send each layer once. The peer refuses a manifest whose layers it does not hold.

  When the connection drops, the peer keeps the part of the layer that arrived and the worker goes on from there, at once while each try gets further and otherwise at the next retry. The digest of the whole layer is checked as before. For other large files, a chunk that fails in passing is sent again instead of giving up the upload session.
