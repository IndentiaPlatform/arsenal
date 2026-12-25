---
title: Cleanup policies
description: Delete old packages, builds and release bundles on a schedule, try a policy with a dry run and read what each run removed.
order: 9
---

# Cleanup policies

**Cleanup policies** (`/admin/cleanup`, under **Administration**) delete old content on a schedule. There are three kinds:

| Kind | Deletes |
|---|---|
| **Packages** | Package versions in repositories. |
| **Builds** | Build information, and optionally the build's artifacts. |
| **Release bundles** | Release bundle versions. |

Cleanup policies exist on the compatibility backend only. The native backend has no cleanup screen.

> **Note:** A policy that runs deletes for real. Always try it with **Dry run** first.

## Create a policy

Choose **Create policy** and pick the kind. The editor has four steps.

### Name and project

- **Key**: letters, digits, `-` and `_`, starting with a letter or digit, at most 40 characters. It cannot change later.
- **Description**: optional.
- **Project**: a project policy only touches that project's items. Without a project, the policy is global.
- **Include every project**: by default a global policy leaves items that belong to a project alone. Switch this on to include them.

### What it looks at

Add names or patterns such as `libs-*` or `**`, and press Enter after each one.

- **Repositories**, **Builds** or **Release bundles**: what to include. Add at least one.
- **Leave out repositories**, **Leave out builds** or **Leave out release bundles**: exceptions.
- For packages also **Package types** (tick at least one), **Packages** and **Leave out packages**.

### Conditions

An item is deleted when it meets every condition you set. Set at least one age, or the editor refuses the policy.

| Condition | Kinds | Meaning |
|---|---|---|
| **Created more than … months ago** | All | Whole months. |
| **Not downloaded for … months** | Packages | Whole months. |
| **Always keep the last … versions** | Packages, release bundles | The newest versions are kept whatever their age. |
| **Always keep the last … builds** | Builds | The newest builds are kept. |
| **Delete the build's artifacts too** | Builds | Otherwise only the build information is removed. |
| **Keep versions promoted to** | Release bundles | Environments; a version promoted to one of them is never deleted. |

Leave a month field empty to not use that condition. Leave the keep field empty to keep none on purpose.

### Schedule

- **Schedule (cron)**: when the policy runs while it is enabled. The default is `0 0 3 ? * SUN`, Sunday at 03:00.
- **Enabled**: a disabled policy only runs when you start it by hand.
- **Most items per run** and **Longest run (minutes)**: optional limits.
- **Skip the trash can** (packages): deleted packages are gone at once instead of being kept in the trash can.

Choose **Create policy** to save.

## Manage policies

The **Policies** tab lists every policy with its kind, project, what it deletes, its schedule and an **Enabled** switch. Filter by name or description, or by kind.

Per policy:

- **Dry run** starts a run that deletes nothing. The **Runs** tab shows what it would delete.
- **Run now** deletes everything the policy matches, after you confirm.
- **Edit** opens the editor. The key stays the same.
- **Delete** removes the policy and its schedule. Its past runs stay in the history.

For all policies at once:

- **Stop all runs** stops every running cleanup. What it already deleted stays deleted.
- **Disable all policies** stops scheduled runs until you enable policies again. Running cleanups are not stopped.

## Read the runs

The **Runs** tab lists scheduled and manual runs with their mode, state (**Running**, **Completed**, **Failed**, **Stopped** or **Unknown**), start and end time, number of items and size.

- **Summary** shows what a run deleted, or for a dry run what it would delete.
- **Report** downloads the full report of a run.

Cleanup of container repositories works differently; see [Containers](/docs/containers/index).
