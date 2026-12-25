# OCI distribution and Dragonfly

An instance administrator can copy a hosted OCI image to a different
registry or ask Dragonfly to warm its peers. Open **Distribution** at
`/distribution`. A repository-scoped token cannot submit jobs or read the
history. The release-bundle preview on the same page remains a dry run.

## Copying images to another registry

Configure every API and worker node with the same settings. Use a pull-only
service account on Arsenal and a separate account with pull and push access
to the destination namespace. Arsenal needs read access there to check
existing layers and to verify the published manifest. All endpoints use
HTTPS. The backend uses the configured CA bundle.

| Environment setting | Purpose |
| --- | --- |
| `ARSENAL_OCI_SOURCE_URL` | HTTPS origin serving the Arsenal Docker API, such as `https://registry.example.org`. |
| `ARSENAL_OCI_SOURCE_USER` | Username of the pull account. Omit for a preissued bearer token. |
| `ARSENAL_OCI_SOURCE_SECRET` | Source password or bearer token. May be omitted for an anonymous source. |
| `ARSENAL_OCI_PUSH_TARGETS` | JSON array of destinations. The default is an empty array. |
| `ARSENAL_OCI_TARGET_<ID>_SECRET` | Destination password or bearer token, using the uppercased target ID. |
| `ARSENAL_OCI_BLOB_ORIGIN` | Optional HTTPS origin for signed object-store downloads. Set only when Arsenal redirects blob GETs to this origin. |

Have your secret manager supply the credentials when the server starts.
For a read-only secret file, use the corresponding `_FILE` setting. Never
include credentials in target JSON, image names or URLs. A password needs
a matching username. Without the username a supplied secret is used as
a bearer token.

For example, set `ARSENAL_OCI_PUSH_TARGETS` to the following array.

```json
[
  {
    "id": "production",
    "repository": "docker-hosted",
    "registry": "https://harbor.example.org",
    "namespace": "platform",
    "username": "robot$arsenal",
    "on_push": true
  },
  {
    "id": "partners",
    "repository": "partner-images",
    "registry": "https://registry.example.net",
    "namespace": "shared",
    "token_origin": "https://login.example.net",
    "username": "registry-writer"
  }
]
```

The example requires `ARSENAL_OCI_TARGET_PRODUCTION_SECRET` and
`ARSENAL_OCI_TARGET_PARTNERS_SECRET`. IDs contain 1–40 lowercase ASCII
letters, digits or underscores. Use a distinct ID per destination.
`token_origin` authorizes an additional HTTPS origin for the registry's
Bearer challenge. Omit it for an authentication service on the registry
itself. The client rejects cross-origin upload locations, unexpected auth
realms and redirects. A signed object-store URL is fetched without registry
credentials.

With `on_push` enabled, publishing `docker-hosted/team/app:v2` queues a
copy to `harbor.example.org/platform/team/app:v2` in the same transaction
as the source tag. Only client tag publications trigger this rule. Digest-only
children and received Arsenal replicas do not trigger another copy. Existing
tags are not backfilled automatically. A later source-tag move supersedes a
delayed automatic retry. Removing a tag does not delete the destination.
Configure a dedicated destination namespace to avoid conflicting writers.
Use a different registry for the destination. Arsenal rejects its own source
origin. Avoid aliases for the same service or rules that replicate back into
the source repository.

For a one-off copy, choose **External registries**, select the destination,
supply the image path, source tag or SHA-256 digest and an explicit destination
tag, then check the resulting path before choosing **Start copy**. This may
replace the destination tag. The equivalent request uses the configured alias.

```http
POST /api/v1/registry-distribution/jobs
Content-Type: application/json

{"image":"docker-hosted/team/app","reference":"v2","target":"production","tag":"release"}
```

The worker pins the source digest, streams absent blobs and publishes child
manifests before the top-level index. It reads the published manifest back
and checks its digest. Both registries must support the Docker Registry HTTP
API v2, including HEAD on blobs, monolithic blob PUT after upload initiation
and tag or digest manifest requests. OCI image manifests and indexes and
Docker schema 2 manifests and lists are supported. Separate signatures,
referrers, retention settings and access policies are outside the image's
dependency tree. Configure downstream verification independently.

Limits per copy are one hour, 8 MiB per manifest, eight nested index levels
and 16,384 objects. Large blobs stream without buffering the whole image.

## Checking an Arsenal peer mirror

For replication between two Arsenal sites, enable a peer subscription in
`mirror` mode and give it a cron schedule in UTC. On each due pass Arsenal
also checks older OCI deliveries. It reuses completed push tasks, starting
with the oldest, and keeps up to 256 checks outstanding per subscription.
New publications and the initial synchronization take priority. For a large
repository choose a schedule that allows several passes to cover every tag.
At 15-minute intervals, 1,024 completed pushes need at least four passes.

The receiving Arsenal checks its own storage. It verifies the local tag,
manifest registration and object, and answers separate checks for configs,
layers and child manifests. The sender supplies missing objects in dependency
order. A different digest on a live tag raises a conflict for the operator
to resolve. Older peers without the manifest check receive a manifest PUT.
These checks establish presence and recorded sizes. They do not rehash every
stored layer. Registry read-only mode, the upstream pause switch and store
pressure defer new work.

## Warming Dragonfly peers

Configure `DRAGONFLY_MANAGER_URL`, `DRAGONFLY_REGISTRY_URL` and
`DRAGONFLY_TOKEN` as described in [registry operations](registry-operations.md).
Manager and peers need pull access to the selected registry through their own
deployment. Arsenal sends the Manager token only to Manager. It never sends a
registry password with the preheat request.

Open **Dragonfly preheat**, enter the image, select one seed peer, every seed
peer or every peer, and enter at most 64 different positive scheduler cluster
IDs separated by commas. An empty list selects all scheduler clusters.
Use a digest to pin manual jobs. A request returns HTTP 202 and the Manager
job ID. Use **Refresh status** or `GET /api/v1/dragonfly/preheat/{id}`.
Only `SUCCESS` confirms that Dragonfly completed the requested operation.
See the [Dragonfly jobs API](https://d7y.io/docs/v2.2.0/advanced-guides/preheat/).

```http
POST /api/v1/dragonfly/preheat
Content-Type: application/json

{"image":"docker-hosted/team/app","reference":"v2","scope":"all_peers","scheduler_cluster_ids":[1,3]}
```

To warm new images automatically, set `DRAGONFLY_PREHEAT_RULES` on all
nodes to the following JSON array. Each rule covers one hosted repository.
Automatic jobs use the digest of the published tag. Supported scopes are
`single_seed_peer` (default), `all_seed_peers` and `all_peers`.

```json
[{"repository":"docker-hosted","scope":"all_seed_peers","scheduler_cluster_ids":[1,3]}]
```

## History and recovery

`GET /api/v1/registry-distribution/jobs` shows configured destinations
and the 100 most recent registry and Dragonfly jobs. The UI filters by
operation. A single worker holds a renewable tenant lease. It resumes the
queue after a restart and defers new work during store contention, read-only
mode or a scheduled upstream pause. A local push acknowledgement confirms
that automatic jobs were queued. Wait for `completed` before relying on
the destination.

Copies have three attempts with delays of 10 and 20 seconds. Choose **Retry**
or send `POST /api/v1/registry-distribution/jobs/{id}/retry` for a failed job.
The retry preserves the pinned digest and checks the operator mapping again.
A failed Dragonfly status check polls the same Manager ID. A definitive
`FAILURE` permits a new Manager job. After an ambiguous submission, check
Manager before starting a new preheat. The worker does not blindly submit
a second job. A successful manual submission still returns its Manager ID
if a local history write fails.
