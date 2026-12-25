---
title: Builds, release bundles and distribution on the legacy backend
description: Build info, release bundles, promotion, lifecycle stages and distribution screens that exist only on the legacy compatibility backend.
order: 5
---

# Builds, release bundles and distribution on the legacy backend

The screens on this page exist only when the web app talks to the legacy compatibility backend. On the IndentiaDB runtime their URLs show "Unavailable on this server", and the IndentiaDB runtime has no release bundles, promotion or lifecycle stages. Even on the legacy backend, some actions only appear when the server offers the service behind them.

These screens are not the same as container [Builds](/docs/containers/builds) on the IndentiaDB runtime.

## Build info

**Builds** at `/builds` lists the build information that CI tools uploaded: build name, last run, start time, project, number of runs and any release bundle created from it.

- Administrators can **Upload build info**.
- On a build at `/builds/<name>` anyone can select runs and choose **Create release bundle**. Administrators can **Delete build**, **Rename…** and **Discard old runs…**.
- A run at `/builds/<name>/<number>` has the tabs **Published modules**, **Environment**, **VCS**, **Issues**, **Build info JSON**, **Diff** and **Release history**, and an **Evidence** tab when the server offers it. **Download artifacts** saves the run's artifacts as a zip.

### Promote a build run

Administrators can select **Promote…** on a run. Set the status, a comment, the target and source repository, whether to copy (otherwise move) and whether to include artifacts and dependencies. Tick **Dry run** to check the promotion without changing anything, then select **Run dry run** or **Promote**.

Build info is what your CI uploaded. Arsenal does not rebuild or reproduce anything to confirm it.

## Release bundles

**Release bundles** at `/release-bundles` lists bundles created on this server and received from other sites, with their versions.

### Create a release bundle

1. Select **Create release bundle** and choose **From builds**, **From release bundles** or **From artifacts** (artifact paths or an AQL query).
2. On **Details**, enter the name and version, and optionally a signing key.
3. Select the content, review it and select **Create**.

### Versions and promotion

A bundle page has the tabs **Versions** and **Stages board**. The stages board has a column per lifecycle stage and **Unassigned** for versions not promoted yet. There is no drag and drop: select a card, then use **Open version**, **Promote…** or **Roll back from {stage}…**.

A version page at `/release-bundles/<name>/<version>` has the tabs **Timeline**, **Content**, **Content graph**, **Spec** and **Properties**, plus **Evidence** when the server offers it. Administrators find **Promote…**, **Roll back from {stage}…** and **Delete version…** under **Actions**.

**Promote…** asks for the **Promotion stage**, copy or move, the **Target repositories** and whether to overwrite existing files. After you submit, the dialog follows the promotion and shows the result of each gate.

Export and import of release bundle archives depend on a server feature that is not offered here; the buttons stay hidden.

## Stages and lifecycle

**Stages & Lifecycle** at `/admin/lifecycle` is for administrators.

- **Stages**: create, edit and delete global stages or stages of the selected project. With a project selected, global stages are read only.
- **Lifecycle**: **Edit lifecycle** to put stages in order, attach and detach them, then **Save**.
- The release stage `PROD` is reserved. It is always the last stage of every lifecycle and cannot be edited, deleted or moved.

## Distribution

Open **Distribution & Edge Nodes** at `/distribution` as an instance administrator.

- In **Edge Nodes**, choose **Register Edge**, run a **Health check** or delete a node.
- In **Distribution Jobs**, preview the destinations of a release bundle. A preview sends no artifacts.
- In **External registries**, choose a configured destination and enter an image path such as `docker-hosted/team/app`, a tag or digest and a destination tag. Check the displayed destination before choosing **Start copy**. This publishes all platforms and can replace the destination tag. Credentials are managed on the server.
- In **Dragonfly preheat**, enter the image path and a tag or digest. Select one seed peer, all seed peers or all peers. Optionally enter up to 64 distinct scheduler cluster IDs separated by commas. Leave the field empty to select all clusters. Choose **Start preheat** and use **Refresh status** to check the Manager job.

**Job history** includes automatic jobs triggered by a push. Wait for **Completed** before relying on a copy or for `SUCCESS` from Dragonfly. **Retry** preserves the original digest for a copy. If Dragonfly did not return a job ID, check Manager for an existing job before starting another.

For the IndentiaDB runtime, see [Supply chain](/docs/supply-chain/index).
