---
section: Fixed
issues: [#0000]
---
- **Every admin screen of the web UI loads without errors on the full registry** (#0000). A walk through all screens found pages that crashed or logged failing calls:
  - The federation dashboard crashed ("e.filter is not a function"). It now reads the backend's `stateList` and `stateSummary` answers and skips the legacy status views the backend refuses.
  - The model hub, container repositories, jobs and supply-chain pages belong to the standalone IndentiaDB runtime. On the full registry their menu entries are hidden, and opening them says so instead of failing with 404s.
  - The trash can lists its folders (`GET /artifactory/api/storage/auto-trashcan[/<repo>/<path>]`) instead of answering 404, so deleted files show up in Artifacts.
  - The replications page reads the list of all replications once instead of asking every repository (one 404 each).
  - The cleanup page sends the required `itemType`. The lock policy shows the configured number of failed sign-ins instead of "Unknown". The trusted-keys tab is hidden where the server does not list trusted keys.
  - A new permission no longer shows validation errors before anything is typed. Password forms carry a hidden username field for password managers.
  - Service status and the server identity show the node as `arsenal` instead of `artifact-keeper`.
  - A signed-out browser goes straight to the sign-in page instead of probing `/api/v1/auth/me` and `/api/v1/auth/refresh` for two 401s. The backend sets a script-readable `ak_session=1` cookie, which carries no credential, next to its session cookies and clears it with them.
  - The token lists (Tokens, Profile, Admin tokens) load again. `GET /access/api/v1/tokens` answered 500, because the store cannot compare a timestamp difference with an interval; the lifetime filter now compares seconds.
  - Projects and Artifacts resolve a remote repository's `<name>-cache` storage to the remote itself, instead of asking for a repository that does not exist (404) or showing "does not exist".
  - The Docker front door forwards the Nexus REST API and repository content (`/service/*`, `/repository/*`) to the backend; before, the web UI's index.html answered them.
