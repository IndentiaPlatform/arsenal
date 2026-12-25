---
title: Getting started
description: What Arsenal is, which backend you are on, and the first steps from sign-in to your first download.
order: 0
---

# Getting started

Arsenal is a registry for artifacts, container images and machine-learning models. Build tools and package managers download from it and publish to it; people use the web app to browse, search, upload and review what is stored.

## Two backends, one web app

The same web app runs against one of two backends. What you see depends on which one your installation uses.

| Backend | What the web app offers |
|---|---|
| Native backend on IndentiaDB | File search, upload and download per repository, your own access rights, the model hub and model catalog, container repositories. Administrators also get supply-chain reports, jobs and the identity provider overview. |
| Compatibility backend (legacy) | The full platform workspace: repository browser, packages, builds, release bundles, search and AQL, projects, and the Administration section. Which actions appear depends on the services the server routes. |

You can tell them apart by the left rail. The compatibility backend shows **Platform** and (for administrators) **Administration**; the native backend shows a single **Registry** rail with **Artifacts**, **Model hub** or **Model catalog**, and the container pages.

> **Note:** A feature the server does not route is hidden or shows **Unavailable on this server**. That is expected, not an error.

## First steps

1. [Sign in](/docs/getting-started/sign-in) with your organization account or an Arsenal account.
2. Learn [the workbench layout](/docs/getting-started/workbench): header, rail, sidebar, project scope and language.
3. [Find things](/docs/getting-started/finding-things) with the header search or the search palette.
4. Make [your first upload and download](/docs/getting-started/first-upload).
5. [Set up your client](/docs/getting-started/set-me-up) (Maven, npm, pip, Docker and others) with **Set me up**.

## Where to go next

- [Concepts](/docs/concepts/index) explains repositories, packages, projects and permissions.
- [Artifacts](/docs/artifacts/index) covers the repository browser, package formats and search.
- [Models](/docs/models/index) covers the model hub.
- [Containers](/docs/containers/index) covers container images.
- [Glossary](/docs/reference/glossary) lists the terms used throughout.
