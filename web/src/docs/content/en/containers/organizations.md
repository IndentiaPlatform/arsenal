---
title: Organizations, teams and members
description: Create an organization, add members and teams, and understand how roles combine.
order: 1
---

# Organizations, teams and members

An organization is the namespace in front of every repository name. It also holds the people and teams that get access, and the storage quota for all its repositories.

## Create an organization

Only a system administrator can create an organization.

1. Open [Organizations](/organizations).
2. Select **New organization**.
3. Enter the **Organization name** and, if you like, a **Description**.
4. Select **Save**. The new organization page opens.

Organization names use lowercase letters, digits, `.`, `_` and `-`. They start and end with a letter or digit and are at most 100 characters long. The name must be unique.

A new organization has no members, no teams and no quota limit. You cannot rename or delete an organization afterwards.

## The organization page

The organization list shows each organization you can see with its description and number of repositories. Owners also see the number of teams, the storage in use and the quota.

An organization page at `/organizations/<org>` has these tabs:

| Tab | Who sees it | Content |
| --- | --- | --- |
| Repositories | Everyone with access | The repositories you can see, with **New repository** for owners |
| Activity | Everyone with access | Activity chart for the organization |
| Usage logs | Everyone with access | Event log of the organization |
| Teams and members | Owners | Member roles and teams |
| Settings | Owners | Description and storage quota |

Members who are not owners only see repositories and events they have at least read access to.

## Give an account a role in the organization

An organization role applies to every repository in that organization, including repositories created later.

1. Open the organization and select **Teams and members**.
2. Under **Direct grants**, select **Grant account access**.
3. Enter the **Account** name and choose a **Role**: **Read**, **Write** or **Admin**.
4. Select **Save**.

The account must already exist in Arsenal and be active. Otherwise you get "Account, tag or image not found." Use **Edit** to change the role and **Revoke** to remove it.

An account with the **Admin** role on the organization is an **owner**. Owners can do everything in the organization, including managing teams, members, quota and mirroring.

## Teams

A team is a named group of accounts inside one organization. A team on its own grants nothing. You give a team a role per repository on the repository's **Access** tab.

To create a team and add members:

1. Open **Teams and members**.
2. Select **New team**, enter the **Team name** and select **Save**. Team names follow the same rules as organization names.
3. On the team card, select **Add member**, enter the **Account** and select **Save**.

Use **Remove member** to take someone out of a team. **Delete team** removes the team and all repository grants that use it.

To grant a team access to a repository, see [Repositories](/docs/containers/repositories#control-access).

## How roles combine

For each repository Arsenal takes the highest of these:

- your organization role,
- **Read**, when the repository is internal,
- the role of every team you are in that has a grant on the repository,
- your direct account grant on the repository.

System administrators and organization owners always have **Admin**.

| Role | Allows |
| --- | --- |
| **Read** | Pull images, browse tags, images, tag history, builds and logs, set up notifications |
| **Write** | Everything in Read, plus push, create and move tags, set expiry, delete and restore tags, copy images into the repository |
| **Admin** | Everything in Write, plus repository settings, access, archive and recover, protect and unlock tags |

Building an image and creating an organization need a system administrator. Mirroring needs an organization owner.

## Automation and CI accounts

Arsenal has no separate robot account type and no screen to create accounts. Automation uses an ordinary account, often called a service account, that an operator creates with the operator CLI. The operator also hands out its account key and can rotate or disable it. See [Administration](/docs/administration/index).

Once the account exists, grant it a role like any other account: on the organization, on one repository, or through a team. Prefer the narrowest grant, for example **Write** on the single repository a pipeline pushes to.

## Organization settings and defaults

On **Settings** an owner can change the **Description** and the **Storage quota in MiB**. Set the quota to `0` for no limit. See [Storage and quotas](/docs/containers/storage-and-quotas) for how usage is counted.

There are no configurable default permissions. These defaults apply:

- New repositories are private. Only owners, system administrators and accounts with a grant can see them.
- Organization roles cover all repositories, so a role given on the organization acts as the default for new repositories.
- New repositories keep all tags (no pruning) and accept pushes.
