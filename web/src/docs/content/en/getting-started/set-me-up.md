---
title: Set me up
description: Get the client configuration for a repository or for build info, with or without a fresh token.
order: 5
---

# Set me up

**Set me up** gives you ready-made configuration for the client of a repository: `settings.xml` for Maven, `.npmrc` for npm, `pip.conf` for pip, `docker login` for container images and so on. You copy the snippets into your tools.

> **Note:** **Set me up** exists on the compatibility backend. On the native backend, see [Files on the native backend](/docs/artifacts/native-registry) and [Use a released model](/docs/models/consuming) for client examples.

## Open the wizard

You can open it from three places:

- the **Set me up** item in the left rail or at the bottom of the sidebar;
- **Set me up** in the user menu;
- the **Set me up** button in the details pane of a repository in [Artifacts](/artifacts). This opens the wizard with that repository already chosen.

## Get the configuration

1. Under **Set up**, choose a repository. Repositories are grouped by package type. You can also choose **Build info upload** to set up uploading build information.
2. Optionally switch on **Generate a token and put it into the snippets**. Arsenal creates a token for your account, valid for 30 days, and fills it in. Otherwise the snippets show `<TOKEN>` where your token goes.
3. Copy the snippets from the tabs:
   - **Configure**: add these to your client configuration once.
   - **Resolve**: how to download from the repository. You need read permission.
   - **Deploy**: how to upload to the repository. You need deploy permission.

For build info, the tabs are **Configure** and **Upload**.

> **Note:** The generated token is only shown in these snippets. Copy it before you close the dialog; it cannot be shown again. You can revoke it later under **Access tokens** in the user menu.

## Which address the snippets use

The snippets use the server's base URL when it is set and you may read it. Otherwise they use the address of the page you are on, and the wizard says so: *No base URL is configured (or you may not read it), so the snippets use this page's address*. Check that address is the one your build machines reach.

For a federated repository, the snippets use the member of the federation on this server.

## Repositories without a Deploy tab

| Repository | What the wizard shows |
|---|---|
| Remote | *A remote repository caches its upstream; nothing can be deployed to it.* |
| Virtual without a default deployment repository | *This virtual repository has no default deployment repository, so nothing can be deployed through it.* |
| Virtual with a default deployment repository | Deploy snippets that point at that local repository. |

## Snippets per package type

The wizard has dedicated snippets for Maven and Gradle, npm, PyPI, Docker and OCI, Helm, Go, Cargo, NuGet, Terraform and agent plugins. Every other package type gets generic `curl` and `~/.netrc` snippets. Every target also gets a **CLI** snippet that registers the server under the name `arsenal`.

See [Package formats and clients](/docs/artifacts/package-formats) for every format with examples.
