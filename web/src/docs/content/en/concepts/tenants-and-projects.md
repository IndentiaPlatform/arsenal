---
title: Tenants and projects
description: How an installation is divided into a tenant and projects, and how the project scope narrows what you see.
order: 2
---

# Tenants and projects

## Tenants

A tenant is the top-level boundary in IndentiaDB. On the native backend, each Arsenal installation serves exactly one tenant, which the operator sets when the server starts. All accounts, files, decisions and model versions of the installation live in that tenant's graphs, and the operator limits the installation's database access to that tenant.

You never choose a tenant in the web app. If your organization needs separate registries, it runs separate installations.

The compatibility backend has no tenants. It uses projects instead.

## Projects

On the compatibility backend a project bundles:

- **repositories** assigned to it, plus repositories shared into it from elsewhere;
- **members**: users and groups with project roles;
- **roles** that apply only inside the project;
- **environments** and **stages** of its own, next to the global ones;
- an optional **storage quota**, shown as **Within quota**, **Near quota** or **Over quota**.

Each project has a **Key**, such as `payments`. Repositories that belong to no project are listed under unassigned repositories. Administrators manage projects under [Projects](/admin/projects); see [Administration](/docs/administration/index).

## The project scope

The header field **Project scope** narrows what you see to one project:

- [Artifacts](/artifacts) lists only the project's repositories.
- [Packages](/packages), builds, release bundles and searches cover only those repositories.
- Several administration lists, such as cleanup policies and environments, show the project's entries.

Choose **All projects** to clear the scope. The scope is part of the address (`?project=<key>`), so a link you share keeps it.

> **Note:** The scope only filters. It does not grant access: you still see only what your permissions allow.

The native backend has no projects and no scope selector.
