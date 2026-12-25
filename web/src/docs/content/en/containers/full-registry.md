---
title: Docker and OCI in the full runtime
description: Route images through one HTTPS host, protect releases, configure builds and recover a delayed transfer.
order: 0.5
---

# Docker and OCI in the full runtime

Use this guide if you manage hosted, remote and virtual repositories under [Administration](/admin/repositories). The standalone [native registry](/docs/containers/index) has its own organization and build model. Both runtimes can store metadata in IndentiaDB.

## Publish and pull

1. Edit a Docker repository. Under **Advanced**, enable the registry path and save routing. An existing connector can stay in use. A connector hostname only changes client instructions. The network must already expose the port.
2. Copy the client commands from **Set Me Up**. With path routing, push to a hosted repository such as `registry.example.org/docker-hosted/team/app:v1`. Test pulls from the virtual group separately.
3. For automation, use a project robot with only the permissions needed. On the Harbor v2 API a project is a Docker repository key and an image can have a nested path such as `team/app`. The API implements selected project, repository, artifact, tag, label and robot operations.
4. To keep releases fixed, set immutable patterns such as `release-*` in **Container policy**. To require Cosign signatures, configure trusted public keys. Test a signed and an unsigned digest before rolling the policy out. A multi-platform index and its platform manifests need separate evidence. Keys and signatures must be available on the site enforcing the policy.

## Build and distribute

Under [Builds](/builds), select a configured project on a protected GitLab branch. A runner builds the Dockerfile with Buildah and publishes the commit SHA as the tag. The Git push trigger needs a configured webhook. Compare the resulting digest in Arsenal. A successful CI job alone cannot establish that the image was published to the expected repository.

Under [Distribution](/distribution), choose a configured OCI destination to copy an image, or use Dragonfly Manager to preheat peers. Run once or configure the operation for new pushes. Check the job record for failures. Copying an image transfers its manifests and blobs. Manage signatures, access and retention separately.

## Bridge a replication delay

Open [Transfers](/admin/monitoring/transfers) and expand **Servers and replication subscriptions**. Register the receiving server, select the hosted repository and enable **Uploads and scheduled catch-up**. Save the subscription and queue missing files. Check each task's path, peer and progress. The source checksum describes the current content. Verify the destination by digest. For a failed push, correct the cause and choose **Retry push**.

For immediate pulls, create a remote Docker repository on the receiving site pointing to the publishing registry. In the receiving hosted repository's routing settings, enter the remote key and source namespace, for example `publisher-proxy/docker-hosted`. The reader needs access to both repositories. Use a single direction. Only misses use the remote, so deploy by digest when tags can move. A local manifest deletion remains authoritative.

If a pull finishes before replication, Arsenal can reuse fresh cached layers and image configurations. Both sites must support reuse. The replication account needs write access to the hosted repository and read access to the configured remote. Arsenal checks the size and SHA-256 before saving a separate hosted copy. You can then clear the proxy cache. If a copy is missing or invalid, replication transfers the missing bytes as usual.

For package files, put the local hosted repository first and the publishing site's remote proxy second in a virtual repository. Pull from the virtual repository and replicate to the hosted one. A trusted replication account with read access to the remote can reuse a fresh copy if the format, path, size and SHA-256 match. Arsenal still commits package metadata. A miss or a failed check falls back to the usual transfer.

Use file replication for ordinary packages. Deletion and property copying work only between local repositories on the same instance. A matching upload can trigger an event. Schedule regular reconciliation as well.

## Maintenance

**Settings → Registry write access** puts the registry in read-only mode. Check that reads still work, finish maintenance and resume writes. Multiple active servers for the same registry need shared storage and the same tenant, database and keys. Two sites with independent databases use replication and can lag behind one another.
