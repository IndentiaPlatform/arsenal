# Moving package and OCI traffic to Arsenal

Use the full runtime for this workflow. The native runtime also uses IndentiaDB but has a different API and registry workspace. For multiple processes serving a single registry, use [active nodes](registry-ha.md). For independent sites, configure peers.

## One HTTPS address

1. Configure the reverse proxy to preserve `/v2/`, the original host and scheme, and upload locations. Forward HEAD, GET, PATCH, PUT, POST and DELETE. Check upload size and timeouts with a representative layer.
2. Open **Administration → Repositories**. Edit each Docker repository, including existing hosted, proxy and group repositories. Under **Advanced**, enable the path on the registry host. Save routing separately. This can coexist with a Nexus connector. The optional connector host is a name or IPv4 address for an existing port. It does not open a port on the proxy.
3. Check **Set Me Up**. With the path enabled, the generated reference is `registry.example.org/docker-hosted/team/app:tag`. Use a hosted destination for pushes. Confirm a known tag and a digest via both HEAD and GET with a scoped client. A challenge alone only proves that the registry answered.

An administrator can replace the same routing options with `PUT /artifactory/api/repositories/{key}/docker-routing`. Example for the site that needs to pull while waiting for replication:

```json
{"usePath":true,"connectorHost":null,"fallback":"site-a-proxy/docker-hosted"}
```

Create `site-a-proxy` as a remote Docker repository whose upstream is the other site's HTTPS registry origin. Give it a read-only service account. The optional suffix selects the upstream namespace. The mapping is bound to the remote's ID. Save it again after recreating that repository. Set `fallback` to null to disable it.

Only authenticated users with access to both repositories can use the fallback. It fetches missing manifests and blobs via the existing remote proxy. Configure one direction. Preserve the `X-Arsenal-Registry-Hop` header so a peer will not delegate the same miss again. A local manifest deletion takes precedence. An existing tag can name an older version during replication. Deploy by digest or unique commit tag. A remote fetch does not certify replication or replace the local signature policy. Publish the required signatures at the consuming site.

## Replication and recovery

Open **Administration → Monitoring → Transfers → Servers and replication subscriptions**. Register the receiving Arsenal server and configure peer authentication. Select a hosted repository. Choose **New uploads** for event delivery or **Uploads and scheduled catch-up** for additional reconciliation. Keep the saved path filters in mind. Use **Queue missing files** for an initial pass. Disabled subscriptions retain their filters.

- A hosted OCI publication and its eligible peer tasks commit together. A failed queue write fails the publication. A successful response means queued, not delivered. The receiver writes dependent blobs and child manifests before making a parent available.
- Inspect the peer, path, progress and current source SHA-256. A moved tag may have a different current checksum. This field is not a historical destination receipt. Retry a failed push from the transfer list after fixing its cause. The retry endpoint is `POST /api/v1/peers/transfers/tasks/{id}/retry`. A task already rearmed or with an inactive subscription returns a conflict.
- Check logs for `registry store contention`. The resource, wait time, timeout flag and free permits distinguish reader exhaustion, connection exhaustion and projection contention. Mirror work and new dispatches back off during pressure. Each process runs up to four peer transfers by default. Set `ARSENAL_PEER_TRANSFER_CONCURRENCY` to an integer from 1 through 128 to tune that budget. Per-peer limits still apply. Measure again with simultaneous builds and a catch-up run.
- For a different vendor's registry, use [OCI distribution](registry-distribution.md). A compatibility file push is not an OCI image copy.

### Compatibility file replication

An event delivers one matching upload. Scheduled reconciliation covers missed or failed events. Only an in-process file target supports property copying and deletion. A file listing uses ordered pages at a single revision. Listing errors, a failed copy or a partial event cannot authorize deletion. Test the path filters on a disposable target before enabling deletion. External HTTP replication uploads matching files and leaves unrelated target files alone.

### Migrating an existing Quay timer

The [checked copy helper](../scripts/registry-sync/checked_copy.py) and [preparation utility](../scripts/registry-sync/prepare.py) adapt an existing four-column export timer and JSONL copy worker. They are not a standalone Quay connector. Run the utility on the timer host with the two existing file paths. The default operation checks the source structure and compiles the transformed scripts without installing. With `--install` it writes a private backup, a separate digest-pinned worker, a helper and finally the updated timer. The shared copier is unchanged. To roll back, restore the original timer from its backup with its prior owner and mode.

A run starts with one worker by default and uses at most two. It retries only transient failures, with a new plan for each attempt. A nonzero exit, invalid or incomplete receipts, or a mismatch on destination read-back keeps the last successful watermark. The next scheduled scan includes outstanding entries again. Inspect the JSONL records alongside the timer outcome. A copied mutable tag can have moved since inventory capture. The next overlapping scan reconciles new pushes. The timer excludes build-cache repositories. Test cache migration in CI separately.

## Evidence to collect before switching over

1. Use [the Buildah proof](../scripts/ci/registry-proof/README.md) to fetch dependencies and base images, write the cache, push an image and verify cache reuse on the dependency step. Change the source and verify the image changes. Check for 5xx responses even when the job recovers.
2. Pull the pushed digest from the receiving site's normal HTTPS host before replication completes. Compare the digest and verify the workload actually starts. Repeat after delivery with fallback disabled on a test repository.
3. Test an interrupted transfer, a failed queue write, a disabled subscription, an unsigned image and an immutable release tag. Keep the old source available until the workload, retry and recovery checks pass.
4. For site-local failover, run the [two-node test](registry-ha.md) separately. It cannot establish the health of an independent remote site.
