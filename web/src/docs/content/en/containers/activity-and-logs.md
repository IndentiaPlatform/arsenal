---
title: Activity, usage logs and notifications
description: Read activity charts, filter and export usage logs, and follow events in your browser.
order: 9
---

# Activity, usage logs and notifications

Arsenal writes an event for every successful registry operation and every change in the web app, in the same update that changes the data. A refused request leaves no event; a build that fails is still recorded as a build. The events feed the activity charts, the usage logs and the notifications.

## Activity charts

Activity charts appear on [Container repositories](/containers), on the **Activity** tab of an organization and on the **Activity** tab of a repository.

The strip at the top counts four kinds of event:

| Counter | Counts |
| --- | --- |
| Pulls | Manifest downloads by tag or digest |
| Pushes | Manifests pushed |
| Tag changes | New, moved, copied, removed, restored, protected, unprotected and expiring tags, plus the number of tags in each mirror sync |
| Builds | Builds that ran, completed or failed |

Layer uploads and layer downloads are not counted separately.

The chart **Repository activity** shows one stacked bar per day. Days run in UTC.

- Pick the **Period**: 7, 14, 30 or 90 days.
- Select a bar to show only that day in the counters and in **Recent activity**. Select it again, or **All days**, to go back.

**Recent activity** lists the latest eight events of the selected period. A period without events shows zeros; if loading fails you see an error message instead, so no activity and a failed request never look the same.

## Usage logs

Usage logs are available on [Usage logs](/usage-logs) for everything you can see, and on the **Usage logs** tab of an organization or repository.

Each row shows the time, the action, the repository (or the organization for organization-level changes), the account and details such as the tag and digest.

To filter the log:

- **Account, path or digest**: free text over account, `org/repo` and details,
- **Action**: one action, or **All actions**,
- **From UTC** and **Through UTC**: a date range; both dates are included.

The table shows 50 rows at a time; **Show more** adds 50.

### Export

Select **JSON** (the button shows the number of matching events) to download the filtered events as `arsenal-usage.json`. Each event has `org`, `repo`, `actor`, `time` (milliseconds since 1970, UTC), `action` and `detail`.

### What you can see

- Organization owners and system administrators see every event of the organization.
- Other accounts see only events of repositories they can read. Organization-level changes such as team edits are not shown to them.
- Arsenal loads the latest 2,000 events per organization. When there are more, the page says "Based on the latest 2,000 events per organization." Older events are kept but not shown or exported in the web app.

### Actions

| Action | Shown as | Logged when |
| --- | --- | --- |
| `createOrg` | Organization created | An organization is created |
| `orgSettings` | Organization settings | Description or quota changes |
| `member` | Membership | An organization role is granted, changed or revoked |
| `team` | Team created | A team is created |
| `teamRemove` | Team removed | A team is deleted |
| `teamAdd` | Team member added | An account joins a team |
| `teamDrop` | Team member removed | An account leaves a team |
| `createRepo` | Repository created | A repository is created |
| `repoSettings` | Repository settings | Repository settings are saved |
| `userGrant` | Account access | A repository grant for an account changes |
| `teamGrant` | Team access | A repository grant for a team changes |
| `archive` | Archived | A repository is archived |
| `recover` | Recovered | A repository is recovered |
| `upload` | Layer upload | A layer upload completes |
| `push` | Push | A manifest is pushed |
| `pull` | Pull | A manifest is downloaded |
| `tag` | Tagged | A tag is created or moved in the web app |
| `delete` | Tag removed | A tag is deleted |
| `restore` | Restored | A tag is restored from history |
| `copy` | Copied | An image is copied in from another repository |
| `expire` | Expiration | An expiry is set or cleared |
| `protect` | Protected | A tag is protected |
| `unprotect` | Unprotected | A tag is unlocked |
| `build` | Build | A build ran |
| `mirrorRule` | Mirror configured | A mirror rule is set, synced or stopped |
| `mirror` | Tags mirrored | A sync changed tags in a destination |

## Notifications

The **Notifications** tab of a repository gives you a personal inbox of events for that repository.

> **Note:** Notifications exist only in your browser. Arsenal sends no e-mail, chat message or webhook, and your choices do not follow you to another browser or device.

1. Open the repository and select **Notifications**.
2. Under **Notifications in this browser**, tick the events you want: `build`, `push`, `delete`, `mirror`, `restore`, `tag`, `pull` or `protect`.
3. New matching events appear under **Unread**, with their number.
4. Select **Mark all read** to empty the list.

The list refreshes every 30 seconds while the page is open. Nothing is collected while it is closed; when you come back, events since your last **Mark all read** appear, as long as they are among the latest 2,000 events of the organization.

If your browser blocks local storage, you see "Preferences could not be saved." and your choices last only until you leave the page.
