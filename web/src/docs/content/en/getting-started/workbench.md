---
title: The workbench
description: The header, the left rail, the sidebar, the project scope, the theme and the language switch.
order: 2
---

# The workbench

Every page of Arsenal shares one frame: a header across the top, a narrow rail and a sidebar on the left, and the page itself with a breadcrumb trail above it. The footer shows the Arsenal version.

## Header

From left to right:

| Element | What it does |
|---|---|
| Arsenal logo | Opens the start page, keeping the current project scope. |
| Sidebar button | Shows or hides the sidebar. Arsenal remembers your choice on this device. |
| Project scope | Limits list pages to one project, or shows **All projects**. Compatibility backend only. See *Project scope* below. |
| Search | Searches artifacts, packages, builds or release bundles. See [Finding things](/docs/getting-started/finding-things). |
| Language button (**EN** or **NL**) | Switches between English and Dutch. |
| Theme button | Switches between the dark theme (default) and the light theme. |
| User menu (your initials) | **Edit profile**, **Generate token**, **Access tokens**, **Set me up** and **Sign out**. On the native backend only **Sign out**. |

On a narrow screen the rail and sidebar move into a menu behind the button at the far left of the header.

## Left rail and sidebar on the compatibility backend

The rail switches between workspaces; the sidebar lists the pages of the current one.

- **Platform**: **Overview**, **Artifacts**, **Packages**, **Builds**, **Release Lifecycle** and **Search**. Administrators also see the **Registry** and **Supply chain** groups here.
- **Administration** (administrators only): grouped under **Registry**, **Supply chain**, **Identity & access**, **Projects**, **Operations** and **System**.
- **AQL** opens the [AQL query page](/docs/artifacts/aql).
- **Set me up** opens the [client configuration wizard](/docs/getting-started/set-me-up).
- **Service status** (administrators only) opens the service status page.
- **Collapse** / expand at the bottom of the rail shows or hides the rail labels.

At the bottom of the sidebar, a link takes you from **Platform** to **Administration** and back.

### The Overview page

[Overview](/) is the start page. It shows whether the service is **Online**, the server version, who you are signed in as, and key figures: **Repositories** and **Package formats** for everyone, plus **Artifacts** and **Storage used** for administrators. Below that you find the largest repositories, the mix of repository types and the most recent builds. Administrators can create a repository with **New repository** and see a **Get started** checklist (create a repository, add users, set the base URL) until they choose **Hide**.

## Left rail on the native backend

The native backend has a single **Registry** rail. The sidebar groups the same pages:

| Group | Pages |
|---|---|
| Registry | **Artifacts**; **Model hub** for administrators, **Model catalog** for everyone else |
| Containers | **Organizations**, **Container repositories**, **Builds**, **Usage logs** |
| Operations | **Supply chain** and **Jobs** (administrators only) |
| Identity | **My access**; **Identity providers** for administrators |

Other addresses show **Unavailable on this server** with a link back to the artifacts. See [Containers](/docs/containers/index) and [Supply chain](/docs/supply-chain/index) for those sections.

## Project scope

On the compatibility backend the header field **Project scope** narrows list pages (artifacts, packages, builds, search and most administration lists) to the repositories and items of one project. Choose **All projects** to see everything you may read.

The scope is kept in the address as `?project=<key>`, so a scoped link you share opens with the same scope. The breadcrumb trail shows the project key while a scope is active. The model hub ignores the scope.

## Language

Choose the language button in the header to switch between English and Dutch. The button shows the current language (**EN** or **NL**). Arsenal stores your choice on this device. Without a stored choice it follows your browser language: Dutch for a Dutch browser, English otherwise.

Most of the interface is translated. A few screens are still English only, such as the two-factor enrollment during sign-in. Content that comes from the server, such as error messages and repository descriptions, appears as the server sends it.

## Theme

Arsenal starts in the dark theme. The theme button switches to the light theme and back; the choice is stored on this device.

## Page titles and breadcrumbs

The breadcrumb trail above each page shows the workspace and the page. The browser tab shows the page title followed by "· Arsenal", which helps when you keep several Arsenal tabs open.
