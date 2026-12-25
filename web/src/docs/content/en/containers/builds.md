---
title: Builds
description: What a scratch build does, how to start one and how to read its log.
order: 7
---

# Builds

The full runtime supports Dockerfile builds on GitLab runners and Git push triggers under [Builds](/builds). See [Docker and OCI in the full runtime](/docs/containers/full-registry) for prerequisites. This page describes scratch builds in the standalone native runtime.

A build in Arsenal packages **one reviewed file** from a generic file repository into a new OCI image and tags it. It is meant for shipping a single binary or data file as a pullable image.

> **Warning:** A build is not a Dockerfile build. No Dockerfile, shell or user command runs, there is no base image, and no build trigger starts a build. See [What a build is not](#what-a-build-is-not).

## What a build produces

From the source file Arsenal makes an image with:

- one layer, holding the file at `/app/<file-name>` with a fixed timestamp,
- file mode `0755` when you choose the executable option, otherwise `0644`,
- an entrypoint `/app/<file-name>` when you choose the executable option,
- platform `linux/amd64` or `linux/arm64`, as you choose,
- the labels `org.opencontainers.image.title` (`app/<file-name>`) and `io.arsenal.source.sha256` (the SHA-256 of the source file).

The result is deterministic: the same file with the same platform and executable choice always gives the same digest.

Because the image contains nothing but that file, it only runs as a container when the file is a static executable for the chosen platform.

## Requirements

- You are a system administrator.
- The target repository is not read only, archived or a mirror destination.
- The source file is in a generic file repository in Arsenal, at most 32 MiB, and has been released or otherwise cleared for download. Files that are still held after upload are refused. How files are released is described in [Artifacts](/docs/artifacts/index).
- The target tag is not protected.

## Start a build

1. Open the repository and select the **Builds** tab.
2. Select **New build**.
3. Fill in:
   - **Source repository**: the generic file repository that holds the file, for example `inventory`,
   - **File path**: the path of the file in that repository, for example `tools/agent`,
   - **Tag**: the tag to create or move,
   - **Platform**: `linux/amd64` or `linux/arm64`,
   - **Use as executable entrypoint**: tick for a program, leave off for data.
4. Select **Start build**.

The build runs at once. When it completes, the tag points to the new image, which you can pull like any other. If the tag already existed, it moves and the previous digest stays in [Tag history](/docs/containers/tag-history).

## Follow and repeat builds

The **Builds** tab of a repository lists its builds. [Builds](/container-builds) in the sidebar lists builds across all repositories you can see. Use **Find builds** to search on repository, tag, account, path, status, digest or build ID.

Each build shows **Completed** or **Failed**, the reference, the short output digest, the start time and the account. Expand it to see the platform, the duration, the build ID and the log. A completed build log looks like this:

```text
Source inventory/tools/agent
Verified sha256:<source-sha256>
COPY /app/agent · 10752 bytes
Published v1 · sha256:<image-digest>
```

Select **Rebuild** on a build to open the form with the same values, change what you need and start it again.

## Failed builds

A build fails, and is recorded as **Failed** with a log line explaining why, when:

- the source file does not exist or is not released: "Only released or clean source files can be packaged.",
- the source file is larger than 32 MiB: "Source exceeds the 32 MiB build limit."

Invalid input, such as a malformed path, an unknown platform or a protected tag, is refused before a build starts and leaves no build record.

## What a build is not

| Not available | What to do instead |
| --- | --- |
| Dockerfile or Containerfile builds | Build with podman, docker or buildah in your CI and push the result |
| Build triggers from a VCS provider, webhook or CI system | Start builds in the web app, or push images from CI |
| Running commands or scripts during a build | Prepare the file before you upload it |
| Base images or multiple files | Build the image elsewhere and push it |

The **Builds** page also lists these under **Not available in this runtime**.
