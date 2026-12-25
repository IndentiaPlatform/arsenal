---
title: Environments and lifecycle
description: Environments, stages and the lifecycle that release bundle versions are promoted through.
order: 6
---

# Environments and lifecycle

These concepts exist on the compatibility backend only.

## Environments

An **environment** names a place your software runs or a step it passes through, such as `DEV`, `QA` or `PROD`. Roles grant their actions per environment, so a member can have more rights in `DEV` than in `PROD`.

- **Global environments** can be used by every project.
- **Project environments** belong to one project.

An environment name starts with a letter, holds letters, digits, `-` and `_`, and is at most 32 characters. Names are unique regardless of case. Administrators manage them under [Environments](/admin/environments).

## Stages

A **stage** is a step in the release process with a set of repositories assigned to it. There are two categories:

- **Promote stages** can be part of a lifecycle.
- **Code stages** cannot.

Stages are global or belong to a project.

## The lifecycle

The **lifecycle** is the order in which release bundle versions are promoted through stages. There is a global lifecycle and one per project. The release stage, `PROD` unless your server names another, is always the last stage and cannot be moved or detached.

A stage that is in the lifecycle cannot be deleted; detach it first. Administrators edit stages and the lifecycle under [Stages & Lifecycle](/admin/lifecycle).

## How this ties together

1. A build publishes files to repositories.
2. The files are gathered in a release bundle version.
3. The version is promoted from stage to stage along the lifecycle, up to the release stage.
4. Roles and environments decide who may act at each step.
5. Cleanup policies can keep versions that reached certain environments; see [Cleanup policies](/docs/artifacts/cleanup-policies).

Release bundles and promotion are described in [Supply chain](/docs/supply-chain/index).
