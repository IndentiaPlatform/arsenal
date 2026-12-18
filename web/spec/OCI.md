# Container registry requirements

Arsenal on IndentiaDB at 8e30dd4 stores generic files and models. The old
package backend and demo do not give this runtime an OCI distribution API.
Container metadata must be tenant scoped, separate from generic files, and
shared between the web workspace and registry clients. No synthetic activity
in the production UI. Keep existing sessions, roles, URLs and data intact.

The reference is the [Quay user guide](https://docs.redhat.com/en/documentation/red_hat_quay/3.16/pdf/use_red_hat_quay/Red_Hat_Quay-3.16-Use_Red_Hat_Quay-en-US.pdf),
[organization management](https://docs.redhat.com/en/documentation/red_hat_quay/3.16/html/use_red_hat_quay/organizations-overview),
[mirroring](https://docs.redhat.com/en/documentation/red_hat_quay/3.16/html/manage_red_hat_quay/repo-mirroring-in-red-hat-quay),
[retention](https://docs.redhat.com/en/documentation/red_hat_quay/3/html/manage_red_hat_quay/red-hat-quay-namespace-auto-pruning-overview)
and the [OCI Distribution specification](https://github.com/opencontainers/distribution-spec/blob/main/spec.md).

| Area | Acceptance |
| --- | --- |
| Organizations | Create, describe, find, inspect storage, restrict access, manage teams and members, organization and repository roles, automation accounts, defaults and quotas. |
| Repositories | List and filter accessible namespaces, create a repository, describe, favorite, configure visibility, retention, read-only mode, delete and recover. Show client commands and exact references. |
| Activity | Show push, pull, tag and build trends per repository, with time period, counts, actors, timestamps and accessible values. Distinguish zero activity and a failed request. |
| Tags | List, filter, inspect digest, manifest, media type, platform, layers, sizes, labels, child manifests and scan evidence. Pull by digest or tag. Create, move, expire, protect and delete tags. |
| Tag history | Retain previous targets, identify actor and time, restore a specific prior digest and handle stale edits. |
| Logs | Filter by organization, repository, actor, date and action. Export the filtered events. Log successful registry operations and changes atomically with state. |
| Builds | Build a new pullable image, show source, status, timestamps, output digest, logs and rebuild. Track CI triggers, Dockerfile and VCS provider execution separately. |
| Distribution | Authorize clients per repository, verify hashes and manifest dependencies, support resumable layer transport, tags and multi-platform indexes. |
| Operations | Track pruning, quotas, mirror rules, event notifications, robot access, scanning and SBOM evidence, signing, replication and garbage collection separately. No inferred security approval. |
| Checks | Use a real isolated IndentiaDB tenant. Exercise an OCI client, access denials and browser workflows on desktop and phone. Document optional services and unsupported behavior. |

## Not provided by this runtime

The workspace lists these on the Builds page and in repository settings, so an
absent control never reads as a passed check.

- Dockerfile builds: a build packages one reviewed file as a scratch layer. No
  Dockerfile, shell or user command executes.
- Build triggers: no VCS provider, webhook or CI trigger starts a build.
- Vulnerability scanning: no scanner runs. Tags show only inventory evidence
  published for a digest.
- Signing: signatures are stored as ordinary artifacts and never verified.
- Geo-replication: blobs live in one storage location. Mirroring copies between
  repositories of this registry only.
- Garbage collection: retention removes tags. Unreferenced blobs stay and count
  towards storage.
- External notifications: notifications appear in the browser only.
