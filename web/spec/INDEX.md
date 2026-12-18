# Arsenal capability index

Generated with `node scripts/inventory.mjs`. These are reference requirements, including external products and historical requests. See [module requirements](REQUIREMENTS.md) for boundaries. An entry does not imply implementation or successful verification.

## Interface (351)

### 1.1 Login, logout and session

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-2e2b481a9a](ui-pages.jsonl#L350) | platform ui on router port 8082 | No exact client match · The platform web UI is served at http://host:8082/ui. |

### 1.2 Shell, navigation, project scope switcher and onboarding

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-ed9089f34d](ui-pages.jsonl#L133) | Classic UI navigation removed | The classic navigation layout was withdrawn on SaaS from July 2024 and in the October 2024 self-managed release. |
| [L-08d9b4a351](ui-pages.jsonl#L206) | onboarding wizard | On first admin login of a self-managed platform a wizard appears (Get Started) and walks through password reset, license, base URL, proxy and default repositories; it does not return after completion except when a new service is added. |
| [L-a6b65c280b](ui-pages.jsonl#L212) | Platform/Administration toggle | Top bar switches between Platform (repos, packages, bundles, projects) and Administration menus. |
| [L-395d0a8d81](ui-pages.jsonl#L227) | Project List drop-down | Top bar selector scopes the UI to a single project or All Projects. |

### 1.3 Header search box (global search)

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c6fffa3a6b](ui-pages.jsonl#L171) | Global search covers RBv2 (default) | From 7.141.0 the top search bar searches release bundles with a v1/v2 toggle defaulting to v2. |
| [L-d4507f3d76](ui-pages.jsonl#L219) | platform search box | A global search box in the UI header lets the user pick an object type (packages, artifacts, builds, release bundles, security) and search from any page. |
| [L-45653de4b5](ui-pages.jsonl#L220) | Platform Search | Global search across packages, artifacts, builds and release bundles v1. |

### 2.1 Repository tree and browsing

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-e8b83d82be](ui-pages.jsonl#L79) | Artifactory > Artifacts > Search/Filters | Tree-page artifact search and filters for artifacts, repositories and folders. |
| [L-88352ab9c1](ui-pages.jsonl#L87) | Artifacts browser (federated repo) | Federated repos appear in the Artifacts tree and are browsed like local repos showing the local member copy. |
| [L-6bb92744b3](ui-pages.jsonl#L89) | Artifacts page repository tree | The Artifacts page shows a hierarchical tree of repositories, folders and files with a context-sensitive details pane. |
| [L-3b900d7557](ui-pages.jsonl#L201) | Native browser | A read-only HTTP directory-listing style view of repository contents outside the main UI. |
| [L-703bab0bac](ui-pages.jsonl#L264) | remote repository browsing | UI can browse upstream contents of remotes that support listing, marking uncached items. |

### 2.2 Item details: General tab, checksums, effective permissions, builds

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-edd2a03787](ui-pages.jsonl#L71) | Artifact browser General tab SHA-256 | The General Information tab of an artifact shows its SHA-256. |
| [L-0f37941af2](ui-pages.jsonl#L72) | Artifact info tab Builds | Lists builds that produced or consumed the item. |
| [L-60eb748f24](ui-pages.jsonl#L73) | Artifact info tab Effective Permissions | Lists users, groups and permission targets applying to the item. |
| [L-b403743807](ui-pages.jsonl#L76) | Artifact info tab General | General tab shows info, dependency declaration, virtual repo associations and checksums of the selected item. |

### 2.3 Properties

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-678702070a](ui-pages.jsonl#L77) | Artifact info tab Properties | Lists properties set on the item. |
| [L-f25ff714bf](ui-pages.jsonl#L88) | Artifacts browser Properties tab | Item detail tab listing properties with controls to add a property or property set, recursively, and delete properties. |

### 2.4 Package-type info tabs

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-bbe794f951](ui-pages.jsonl#L92) | Artifacts tree PyPI Info tab | Selecting a PyPI file in the tree browser shows its package metadata in a PyPI Info tab. |
| [L-d51c4989d0](ui-pages.jsonl#L138) | cran info tab | Artifact browser shows a CRAN Info tab with package metadata. |
| [L-68f13cc039](ui-pages.jsonl#L144) | Debian Info tab | Tree browser tab showing Debian metadata and indexing failure reasons. |
| [L-0be47377cd](ui-pages.jsonl#L145) | docker-info-tab:labels | Tag view lists image labels. |
| [L-392fd87411](ui-pages.jsonl#L146) | docker-info-tab:layers | Tag view lists each layer's id, size, creation time, creating command and digest like docker history. |
| [L-693f40191c](ui-pages.jsonl#L147) | docker-info-tab:list-manifest | Multi-arch tags list nested manifests with digest, OS/arch and size, greying out missing ones. |
| [L-552d8ca520](ui-pages.jsonl#L148) | docker-info-tab:tag-info | Tag view shows tag name, digest, total size and label count. |
| [L-583a90c77d](ui-pages.jsonl#L173) | helm chart info tab | Artifact browser shows a Chart Info tab for chart archives. |
| [L-c6553e8787](ui-pages.jsonl#L319) | ui:conda-package-info | Artifacts tree shows Conda metadata for a selected package file. |

### 2.5 Download, copy, move and delete

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-092553c9d5](ui-pages.jsonl#L78) | artifact-tree:delete-architectures | Context menu action deletes a multi-arch tag with all architectures after confirmation. |
| [L-5214ecdd0f](ui-pages.jsonl#L86) | artifacts browser download | Artifacts page allows downloading a package version via context menu or download icon. |
| [L-fa22585849](ui-pages.jsonl#L317) | ui:artifacts-browser | Artifacts page tree with right-click download, copy, move, delete and delete versions actions. |

### 2.6 Upload / deploy

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-08f4899f56](ui-pages.jsonl#L85) | Artifacts browser Deploy dialog | The artifact browser has a Deploy action letting a user select files and a target path for upload into the selected repository. |
| [L-dc512645ba](ui-pages.jsonl#L213) | Platform > Artifactory > Artifacts > Deploy | UI upload dialog used to deploy a package file such as a collection archive. |
| [L-de90bfc92c](ui-pages.jsonl#L320) | ui:deploy-chef | Artifacts browser Deploy dialog accepts a cookbook upload to a Chef repo. |

### 2.7 Trash can

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-1559dce814](ui-pages.jsonl#L93) | Artifacts tree > Trash Can | When enabled a Trash Can node at the bottom of the tree holds items deleted from local repositories, filtered by user permissions. |

### 2.8 "Set me up" client instructions per package type

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-10530b4780](ui-pages.jsonl#L90) | artifacts:set-me-up | Artifacts page Set Me Up wizard generates per-package-manager client configuration for the instance. |
| [L-6c14987209](ui-pages.jsonl#L225) | project builds Set Me Up | Resources > Builds in a project offers Set Me Up instructions for uploading builds. |
| [L-3fe7a4c7c9](ui-pages.jsonl#L289) | set-me-up:agentplugins | Set Me Up provides token-populated snippets for configuring Agent Plugins clients. |
| [L-9e3a8450ee](ui-pages.jsonl#L290) | set me up (federated repo) | Set Me Up on a federated repo generates client snippets pointing at the local member URL; resolve snippets need READ, deploy snippets need DEPLOY. |
| [L-4571f06891](ui-pages.jsonl#L291) | Set Me Up wizard | User-menu or per-repo dialog generating client config snippets with Configure, Publish and Install tabs per package type. |

### 2.9 Packages view

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-62ed8df8ad](ui-pages.jsonl#L82) | Artifactory > Packages list | A list of all packages across repositories sorted lexicographically with summary of latest versions. |
| [L-ba2dccac53](ui-pages.jsonl#L208) | Package version Builds tab CI Server link | The JFrog package version Builds tab offers a CI Server link back to the publishing GitHub workflow when build-info was published. |
| [L-b42578247e](ui-pages.jsonl#L209) | packages:skills | Packages UI lists skills with metadata extracted from SKILL.md. |
| [L-f8826bc4ca](ui-pages.jsonl#L211) | Packages view | UI listing packages by name with versions and details derived from package metadata. |

### 3.1 Repository list and views

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-f517139ea6](ui-pages.jsonl#L49) | Administration Repositories table | Lists all repositories with last activity and project assignment, plus filters and per-row actions. |
| [L-647e71c070](ui-pages.jsonl#L176) | Inactive repositories view | Lists locals with resolution disabled, offline remotes and federated repos with paused sync. |
| [L-c0f99feb02](ui-pages.jsonl#L255) | Recently Viewed repositories | Shows the 20 repositories most recently created or opened for editing. |
| [L-435e9e99d8](ui-pages.jsonl#L270) | Repositories page project filter | Administration Repositories list is filtered by the project selected in the project switcher, including All. |
| [L-6653ddfd23](ui-pages.jsonl#L316) | /ui/admin/repositories | Admin repositories list with Multi-site column showing Federation, Replication or Both. |

### 3.2 Create and edit local and remote repositories

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-85bd605590](ui-pages.jsonl#L45) | Administration > Repositories > Create a Repository > Local | Wizard with package type selection and Basic, Advanced and Replications tabs. |
| [L-e4de39a9c3](ui-pages.jsonl#L142) | Create Repository wizard (Cargo) | The admin repository wizard offers Cargo as a package type for local and remote repositories with registry URL and sparse index fields. |
| [L-6a49b732cd](ui-pages.jsonl#L271) | Repository Advanced tab Enable CDN Download | Checkbox sending repo downloads to a CDN/cloud provider. |
| [L-d739006113](ui-pages.jsonl#L272) | Repository Advanced tab Enable Redirect Download | Checkbox on local/remote repo Advanced tab turning on download redirect. |
| [L-cfd2ba6faa](ui-pages.jsonl#L314) | /ui/admin/repositories/local/new | New local repository form including a Multi-site tab to add federation members. |
| [L-9cfbf42a58](ui-pages.jsonl#L315) | /ui/admin/repositories/local/{repoKey}/edit | Local repository editor; Multi-site tab edits federation members. |

### 3.3 Virtual repositories

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-d623fd43f6](ui-pages.jsonl#L46) | Administration Repositories create virtual | Virtual repository create/edit form with Basic and Advanced tabs and drag-to-order selected repository list showing effective resolution order. |

### 3.4 Quick repository creation

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-b81fb351c6](ui-pages.jsonl#L239) | quick-repository-creation | Wizard creating local, remote and virtual repos for chosen package types with a name prefix up to 20 chars. |

### 3.5 Federated repositories and members

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-17448a3de1](ui-pages.jsonl#L4) | add-federated-repositories-dialog | Dialog adds members either from connected JPD Deployments list or by typing a repository URL. |
| [L-e6d9770c40](ui-pages.jsonl#L47) | Administration > Repositories > Federated > Federation tab | Tab on an existing federated repo for member management and receiving-only toggles. |
| [L-8ec3b63745](ui-pages.jsonl#L48) | Administration > Repositories > Local > Multi-site tab | Tab where federation members are added and the Receiving Only checkbox is set per member. |
| [L-9caf6b6cec](ui-pages.jsonl#L158) | federated repo Federation tab: add repository dialog | The federated repository edit screen has a Federation tab whose Add Repository dialog lets an admin pick a member from connected deployments or enter a URL. |
| [L-058d5695d8](ui-pages.jsonl#L159) | Federated repository Federation Status dialog | Repository actions menu opens a status window with fully replicated and metadata-only counts, in-progress and failed binary tasks, and a per-mirror table. |
| [L-e1b4ff525c](ui-pages.jsonl#L162) | Federation options hidden on member sites | Repository edit pages on member sites no longer offer federation definition controls. |
| [L-3edf5ecf76](ui-pages.jsonl#L265) | repo-edit:multi-site-tab | Local repo Multi-site tab toggles between Federation and Replication modes and manages members. |
| [L-fbc5294adc](ui-pages.jsonl#L266) | repo-form:federation-tab | Federation tab lists member cards with URL, key, current badge, sync toggle, receiving-only and remove controls. |
| [L-674f479028](ui-pages.jsonl#L267) | repositories:actions:push-configuration | Repositories list action on federated repos pushing configuration to members. |
| [L-3c7b3d402d](ui-pages.jsonl#L268) | Repositories > Federated tab edit | Federated repositories are edited through Basic, Federation and Advanced tabs covering metadata, members, receiving-only mode, sync and proxy. |
| [L-a506a03cc2](ui-pages.jsonl#L269) | Repositories list action Push Configuration | Federated repository actions include pushing the local configuration to members to fix out-of-sync notifications. |
| [L-648aaeb1fa](ui-pages.jsonl#L273) | Repository Federation tab | Federated repo edit page tab listing members with pause/resume controls. |
| [L-82badc8553](ui-pages.jsonl#L313) | /ui/admin/repositories/federated/{repoKey}/edit | Federated repository editor opening on the Federation tab. |

### 3.6 Federation status dashboard

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-7d3fe54b7f](ui-pages.jsonl#L43) | Administration > Platform Monitoring > Federation Status | Dashboard showing federated repository sync status. |
| [L-b1456b565b](ui-pages.jsonl#L160) | federation-dashboard:connection-states | Per-repo view listing members with worst outgoing status and connection rows with latency and queue depth. |
| [L-41157fa8be](ui-pages.jsonl#L161) | federation dashboard | Admin dashboard summarizing health and sync status of all federations. |
| [L-83dfdf7da4](ui-pages.jsonl#L163) | Federation Status dashboard | Admin monitoring page listing federated repos with status panels and drill-down to per-connection details (requires RTFS). |
| [L-3d64e760bb](ui-pages.jsonl#L164) | federation-status:priority-column | Federation Status table flag icon sets a repo to STANDARD or HIGH immediately. |
| [L-6a68b28bd1](ui-pages.jsonl#L165) | Federation Status repository detail | Per-repo view showing in-progress and failed binary replication task counts plus a metadata event connections table. |
| [L-24defbf5ad](ui-pages.jsonl#L166) | Federation Status view | A monitoring screen shows the federation state of each federated repository when RTFS is active. |
| [L-55af7c75d1](ui-pages.jsonl#L217) | Platform Monitoring > Federation Status (legacy) | Admin page listing each remote deployment with binaries to fetch, fetch failures, sync status and most delayed lag, with refresh and top-10 lagging mirrors popup. |
| [L-f69fee1337](ui-pages.jsonl#L218) | platform-monitoring:federation-status | Admin Federation Status dashboard shows whether members are in sync. |
| [L-a996c723c7](ui-pages.jsonl#L311) | /ui/admin/monitoring/federation-status/connection-states/{repoKey} | Per-repository federation member connection states view. |
| [L-77d04ccc41](ui-pages.jsonl#L312) | /ui/admin/monitoring/federation-status | Federation status dashboard listing federated repositories and their health. |
| [L-7b6c601f32](ui-pages.jsonl#L321) | ui:federation-dashboard | Federation Status dashboard shows sync state and allows priority changes. |

### 3.7 Replication

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-0c274f8f45](ui-pages.jsonl#L275) | Repository Replication tab | Local and remote repo edit tab for cron, targets and manual run of replication. |
| [L-4f94d81c27](ui-pages.jsonl#L308) | Topology Replication view | Topology view showing replications involving a JPD with direction arrows and status panel, filterable by source/target repo. |
| [L-6aad16fdab](ui-pages.jsonl#L309) | Topology Replications History tab | Administration > Topology > Replications History lists replications filterable by source or destination repo. |

### 3.8 Repository layouts, property sets and package settings

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-2f6a9462cd](ui-pages.jsonl#L23) | Administration > Artifactory Settings > Packages Settings | Admin page with per-package global toggles such as RPM Recommends tags and SHA-256 repomd. |
| [L-60674a3e7e](ui-pages.jsonl#L24) | Administration > Artifactory Settings > Property Sets | Admin page for creating and editing property sets and their properties and allowed values. |
| [L-296e8522ba](ui-pages.jsonl#L25) | Administration > Artifactory Settings > Repositories Layouts | Lists, creates, duplicates and tests repository layouts. |
| [L-5af509531f](ui-pages.jsonl#L41) | Administration Maven Indexer | Artifactory Settings > Maven Indexer page to configure index calculation. |
| [L-e7b12f4642](ui-pages.jsonl#L237) | property sets admin page | Administration > Artifactory Settings > Property Sets lists, creates, edits and deletes property sets. |

### 3.9 Repository import and export

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-689a560b6d](ui-pages.jsonl#L16) | Administration > Artifactory > Import & Export > Repositories | Admin page to export a local repository to a server path or import one from a server folder or uploaded zip. |
| [L-8a37cbe96e](ui-pages.jsonl#L274) | Repository Import/Export | Admin page with Export, Import and System tabs for moving repository content via server-side paths. |

### 4.2 Search by property, checksum, GAVC, date and archive content

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-edea9b62cc](ui-pages.jsonl#L61) | advanced search filters | An advanced-search panel shows resource-specific filter fields that populate the matching keywords in the search bar. |

### 5.1 Users

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-53534f13e2](ui-pages.jsonl#L329) | User Management Users page | Administration > User Management > Users lists users with sortable columns, partial name/email search and a New user action. |

### 5.2 Groups

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-0720397f95](ui-pages.jsonl#L39) | Administration > Identity and Access > Groups | Lists and manages user groups. |
| [L-d8b6e110d8](ui-pages.jsonl#L327) | User Management Groups page | Administration > User Management > Groups lists groups with a New Group action and edit form. |

### 5.3 Permissions

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-302daae375](ui-pages.jsonl#L57) | Administration > User Management > Permissions | Lists permission targets and offers New Permission with Resources, Users and Groups tabs. |

### 5.4 Access tokens (admin)

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-04dcbe2b69](ui-pages.jsonl#L1) | Access Tokens admin page | Admin page under User Management listing tokens with subject, scope, project key/role, expiry, and revoke action. |
| [L-ec00eedd6b](ui-pages.jsonl#L325) | User Management > Access Tokens > Generate Token | UI generates a scoped token with description, username, service (Artifactory or All) and expiration. |

### 5.5 User profile and identity tokens

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-d4fe4a687d](ui-pages.jsonl#L169) | Generate an Identity Token dialog | Edit Profile offers Generate an Identity Token with optional description, showing the token once with copy. |
| [L-36619f0d67](ui-pages.jsonl#L224) | profile identity token list | The profile lists the user's identity tokens with descriptions and an x to revoke each. |
| [L-bf5ad78d2d](ui-pages.jsonl#L330) | user menu token generation | User icon menu lets a user generate a token and edit settings. |
| [L-ab19d3bb07](ui-pages.jsonl#L331) | User Profile menu | Clicking the user initials opens the profile menu with Edit Profile. |

### 5.6 Global roles

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-b7a4546bfb](ui-pages.jsonl#L170) | Global Roles page | Administration > User Management > Global Roles lists roles in DevSecOps and ML tabs with their enabled actions (All Projects selected). |

### 5.7 Security settings

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-d772aa46c7](ui-pages.jsonl#L20) | Administration > Artifactory > Security > General | Screen holding system-wide security toggles such as basic read of build info and API key management. |
| [L-9845bb12e4](ui-pages.jsonl#L53) | Administration > Security > General | Page with system-wide security settings: anonymous access, hide unauthorized, password policies, basic auth, token settings, SSO and OIDC options. |
| [L-d6aaf54013](ui-pages.jsonl#L328) | User Management Settings page | Admin page hosting security settings such as password encryption policy. |

### 6.1 Projects list, dashboard and project settings

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-159743c1b9](ui-pages.jsonl#L63) | All Projects Overview tab | With All Projects selected it lists projects with list/dashboard toggle, search and create. |
| [L-e15c169358](ui-pages.jsonl#L141) | Create New Project dialog | Administration > All Projects > Create New opens a multi-tab dialog (configure, assign repositories, destinations). |
| [L-1960be23e9](ui-pages.jsonl#L226) | project Edit Settings | Platform admin edits a project's basic settings via Edit Settings above the project. |
| [L-2f5c169acf](ui-pages.jsonl#L229) | Project Overview tab | With one project selected the first Administration tab shows its details with edit/delete controls. |
| [L-73443632d0](ui-pages.jsonl#L233) | project Storage tab | A project-level Storage tab shows artifact size per project repository. |
| [L-0dcf8ea233](ui-pages.jsonl#L234) | Projects dashboard view | All Projects view in dashboard mode shows each project with its admins, quota status and alerts. |

### 6.2 Project members and roles

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-dffe74fb60](ui-pages.jsonl#L5) | Add Members dialog | Project overview or User Management > Members offers +Add Members to pick users/groups and their roles. |
| [L-dc1f50a4d9](ui-pages.jsonl#L228) | Project Members tab | Administration > User Management > Members in a project lists and adds project members. |
| [L-0d851f69f5](ui-pages.jsonl#L230) | Project Roles tab | Administration > User Management > Roles in a project shows Global Roles and Project Roles tabs with Create Project Role. |

### 6.3 Repository assignment and sharing

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-1f55f4e073](ui-pages.jsonl#L232) | Project Sharing dialog | Repository Actions > Project Sharing opens a two-step dialog: sharing permissions then receiving projects. |
| [L-1591d8cbee](ui-pages.jsonl#L236) | Projects unassigned repositories tab | Browse Projects has an Unassigned tab linking to repositories without a project, per repo type tab (local/remote/virtual/release bundle/federated). |
| [L-de717d6652](ui-pages.jsonl#L292) | Shared Repositories view | Shows repos shared across projects with sharing date, permissions and internal remote status. |

### 6.4 Environments

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-e3fc0b0fd6](ui-pages.jsonl#L31) | Administration > Environments (All) | Platform-admin environments page scoped to All showing global environments with Create New Environment and drag-to-reorder. |
| [L-0b3cdcf544](ui-pages.jsonl#L150) | environments page project filter | Administration Environments page filters environments by All or a specific project and offers a Delete action. |

### 7.1 Builds list

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-cfccacfa25](ui-pages.jsonl#L80) | Artifactory > Builds list | Lists published builds by name with last build number, published modules, project and build-info repository columns. |
| [L-63f3646118](ui-pages.jsonl#L122) | Builds page | The builds UI lists published builds and their modules, artifacts and dependencies with storage paths. |
| [L-2dc7c3922a](ui-pages.jsonl#L123) | Builds table Release Bundle column | Builds table shows the release bundle created from each build. |
| [L-744cb3a50b](ui-pages.jsonl#L124) | Builds | Platform UI page listing published builds with run numbers, VCS details and environment metadata. |

### 7.2 Build run detail

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-860788dc86](ui-pages.jsonl#L101) | Build Diff tab | Compares the current run with another run of the same build. |
| [L-9c8fdc43bf](ui-pages.jsonl#L102) | Build Environment tab | Shows environment and system variable counts collected for the build run. |
| [L-2d9122e9a5](ui-pages.jsonl#L104) | Build Info JSON tab | Displays the raw build-info JSON document. |
| [L-490e229c23](ui-pages.jsonl#L105) | Build Issues tab | Shows tracked issues linked to the build. |
| [L-7d974d523b](ui-pages.jsonl#L106) | Build Published Modules tab | Per build number, a tab lists module IDs with artifact counts and artifact/dependency checksum columns. |
| [L-d8f5610433](ui-pages.jsonl#L107) | Build Release History tab | Shows promotion/release history of the build number. |
| [L-887d47cebe](ui-pages.jsonl#L108) | Build run header | Build run view header shows start time, duration, build tool, CI server and build URL. |
| [L-70844a6d22](ui-pages.jsonl#L109) | Build run tab Build Info JSON | Displays the raw build-info JSON record. |
| [L-ba29df1374](ui-pages.jsonl#L110) | Build run tab Diff | Compares the build run with another run of the same build. |
| [L-f7289c7240](ui-pages.jsonl#L111) | Build run tab Environment | Shows collected environment and system variables; zero counts when collection was not enabled. |
| [L-216bc7bca0](ui-pages.jsonl#L113) | Build run tab Issues | Shows issue-tracker work items collected for the build. |
| [L-5f27d04676](ui-pages.jsonl#L114) | Build run tab Published Modules | Shows module ids, artifact counts and checksums plus module dependencies and scopes. |
| [L-20e0c33981](ui-pages.jsonl#L115) | Build run tab Release History | Shows promotion/release history of the build run. |
| [L-60f9272d70](ui-pages.jsonl#L116) | Build run tab VCS | Shows Git revision, URL and branch collected for the build. |
| [L-67c1c043e1](ui-pages.jsonl#L117) | Build VCS tab | Shows source control revision information for the build. |
| [L-0574030822](ui-pages.jsonl#L119) | Builds > build > Published Modules tab | Build detail view listing each module with artifact and dependency counts; Environment tab shows collected variables. |
| [L-7a4763acb2](ui-pages.jsonl#L318) | ui:builds | Builds page shows a build number with dependencies, artifacts, env vars and git context. |

### 8.1 Release Lifecycle: bundle list and versions

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-814241fbf6](ui-pages.jsonl#L83) | Artifactory > Release Lifecycle bundles list | Lists release bundles (created locally or received) with project, version count and latest version. |
| [L-56c95f0d1c](ui-pages.jsonl#L84) | Artifactory > Release Lifecycle page | Lists release bundles v2 with Create Release Bundle menu (From Builds / From Release Bundles). |
| [L-3a30c11eb3](ui-pages.jsonl#L260) | release bundle Versions tab | Lists versions with lifecycle status, tag and last activity time; click opens version details. |
| [L-74e4d599d2](ui-pages.jsonl#L280) | RLM board search and filter | From 7.112.0 the release lifecycle board has search and filter controls, a version counter (7.117.1) and promotion copy/move icons (7.110.1). |

### 8.2 Create release bundle version

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-9a3980868b](ui-pages.jsonl#L121) | Builds page Create Release Bundle | Artifactory > Builds offers Create Release Bundle for one or multiple builds. |
| [L-120b179b64](ui-pages.jsonl#L202) | New Release Bundle wizard: Builds Selection tab | Select build name/version pairs and add one or more builds. |
| [L-d8e071d019](ui-pages.jsonl#L203) | New Release Bundle wizard: Bundles Selection tab | Create a bundle by aggregating one or more existing release bundle versions. |
| [L-42bb8192ab](ui-pages.jsonl#L204) | New Release Bundle wizard: details tab | Wizard first tab takes name, version and optional signing key. |
| [L-e9ea48b96a](ui-pages.jsonl#L258) | Release bundle Actions: Create Version From Release Bundles/Builds | Release bundle page Actions menu creates a new version of the same bundle. |
| [L-338d6b1bba](ui-pages.jsonl#L279) | RLM board create new version from builds/bundles | From 7.80.0 the board actions menu offers creating a new RBv2 version from builds or other bundles. |
| [L-ec0e2a016f](ui-pages.jsonl#L293) | Single build Create Release Bundle with Contents tab | From a build's actions menu; wizard shows Contents tab with modules to review. |

### 8.3 Release bundle version page

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-5fd625da43](ui-pages.jsonl#L2) | activity event details drawer | Clicking an event opens details e.g. promotion source/target stages, gate evaluations and evidence link, or changed policy fields. |
| [L-a3ee6ff25b](ui-pages.jsonl#L240) | RBv2 creation event Spec tab | Shows the JSON definition of the bundle version, with a Download button when too large to display. |
| [L-4e9f986339](ui-pages.jsonl#L245) | RBv2 version Actions > Delete Release Bundle Version | Version page Actions menu offers deletion of the version with a confirmation dialog. |
| [L-40b1ab3382](ui-pages.jsonl#L247) | RBv2 version Actions > Rollback Version | Version timeline action with confirmation dialog performing rollback. |
| [L-208b6baf84](ui-pages.jsonl#L248) | RBv2 version Content Graph tab | Graph of bundle, builds, packages and evidence nodes with provider logo and verified markers; clicking build/package names opens them in a new tab. |
| [L-d3ed329826](ui-pages.jsonl#L249) | RBv2 version Content tab | Table of releasables with name/version, source (build or bundle) and an evidence-present icon. |
| [L-b669d714f1](ui-pages.jsonl#L250) | RBv2 version details sidebar | Version page sidebar shows version details and allows editing the tag. |
| [L-919ebad187](ui-pages.jsonl#L252) | RBv2 version Properties tab | Release bundle version page has a Properties tab to add custom key/value properties. |
| [L-92bd68e62c](ui-pages.jsonl#L253) | RBv2 Version Timeline tab | Default tab on a bundle version page listing all events newest first, with an Actions menu and per-event details. |
| [L-2f670212e7](ui-pages.jsonl#L254) | received version tabs Timeline/Content/Evidence/Properties | A received version shows its edge-local timeline, releasables, distributed evidence and properties. |
| [L-97a62313b4](ui-pages.jsonl#L261) | Release Lifecycle > bundle > version sidebar Tag field | Pencil icon on the Tag field lets the user enter and save a tag for a Release Bundle v2 version. |

### 8.4 Stages board and promotion

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-aa28323cd4](ui-pages.jsonl#L242) | RBv2 New Promotion dialog | Opened by drag-and-drop or Actions > Promote; Promotion Stage tab (signing key, copy/move, target stage) then Target Repositories tab. |
| [L-cc1dadacf0](ui-pages.jsonl#L243) | RBv2 promotion rollback in UI replaces delete-promotion | From 7.127.0 promotions are rolled back from the UI and the delete-promotion icon is gone. |
| [L-dddd48136b](ui-pages.jsonl#L244) | RBv2 Stages Board tab | Kanban of a bundle's versions per stage with unpromoted versions in Unassigned, under Artifactory > Release Lifecycle. |
| [L-ccc8d0da7a](ui-pages.jsonl#L295) | stages board version card tag | A saved RBv2 version tag is displayed on the version's card on the Release Lifecycle stages board. |

### 8.5 Export and import release bundles

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c35f518dbb](ui-pages.jsonl#L155) | Export window copy link | Export window icon copies a shareable link to the archive. |
| [L-b8d9d0dc3d](ui-pages.jsonl#L156) | Export window delete archive | Export window delete icon removes the archive; a delete event is added and the export event shown struck through. |
| [L-007215977c](ui-pages.jsonl#L157) | Export window download archive | Export window download icon fetches the zip locally. |
| [L-29e8ef5060](ui-pages.jsonl#L175) | Import Release Bundle v2 archive (UI) | Air-gap import dialog for an exported bundle archive, same flow as for v1 bundles. |
| [L-22dca1e418](ui-pages.jsonl#L246) | RBv2 version Actions > Export | Version Actions menu has Export with optional path mapping pairs/templates producing a zip archive. |

### 8.6 Stages and lifecycle administration

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-21174fbafb](ui-pages.jsonl#L56) | Administration > Stages & Lifecycle | Page showing available stages on top and the configured lifecycle below, scoped by All Projects or a selected project. |
| [L-5f1b51de10](ui-pages.jsonl#L296) | Stages & Lifecycle admin page | Platform UI offers screens to create stages, assign repos to stages and edit the lifecycle order. |
| [L-30c8d89864](ui-pages.jsonl#L297) | Stages & Lifecycle page lifecycle editor | Administration Stages & Lifecycle page has a Lifecycle section with Edit and Attach/Detach Stages. |

### 8.7 Evidence

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c86b2c8f49](ui-pages.jsonl#L74) | Artifact info tab Evidence | Lists evidence files attached to the selected item. |
| [L-47d4a3686c](ui-pages.jsonl#L91) | Artifacts tree > artifact Evidence tab | For local (or virtual-cached local) artifacts shows evidence table with Verified checkmark, type with provider icon, time, creator and actions. |
| [L-21ef05a357](ui-pages.jsonl#L103) | Build Evidence tab | Shows evidence attached to the build. |
| [L-391aef3409](ui-pages.jsonl#L112) | Build run tab Evidence | Shows evidence attached to the build run. |
| [L-1f10fdba81](ui-pages.jsonl#L118) | Builds > build Evidence tab | Build run evidence table with verified flag, type, time, creator and actions. |
| [L-c0e1a52733](ui-pages.jsonl#L137) | content graph evidence card predicate | Clicking an evidence card in a version content graph opens its predicate. |
| [L-9c16f9c9f8](ui-pages.jsonl#L152) | evidence Spec tab | Evidence detail view has a Spec tab showing the evidence specification. |
| [L-2daf4f0eff](ui-pages.jsonl#L153) | Evidence tab on artifact/package/build | Shows evidence records such as GitHub provenance attached to an artifact, package version or build. |
| [L-96e573d3fd](ui-pages.jsonl#L154) | Evidence viewer up to 3000 lines | From 7.119.0 the UI renders evidence files up to 3000 lines (was 1500); larger ones are downloadable. |
| [L-6596cff275](ui-pages.jsonl#L207) | Package evidence table | From 7.107.1 a package version page lists its evidence. |
| [L-6f30e24cd6](ui-pages.jsonl#L210) | Packages > version Evidence tab | Package version evidence table filtered by a selected repository, with view and download actions. |
| [L-a232e583a9](ui-pages.jsonl#L241) | RBv2 evidence table includes artifact evidence | From 7.155.3 the RBv2 evidence table lists evidence of contained artifacts as well as the bundle's own. |
| [L-a0de6f3efb](ui-pages.jsonl#L251) | RBv2 version Evidence tab | Evidence table for the bundle and its contents with verified flag, type, subject, timestamp and creator, plus download/view actions. |

### 9.1 General settings

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-f8afdaa05a](ui-pages.jsonl#L6) | Admin > General > Settings Custom URL Base | Field holding the base URL (load balancer) used in generated links. |
| [L-c488d251a0](ui-pages.jsonl#L15) | Administration > Artifactory > General > Settings | General configuration screen grouping general, HTTP, backup, indexer, security and signing settings that apply after Save. |
| [L-1e74a65383](ui-pages.jsonl#L22) | Administration > Artifactory Settings > General Settings | Admin-only page holding global Artifactory settings, saved with a Save button. |
| [L-4673cfba09](ui-pages.jsonl#L36) | Administration general settings page | General Management > Settings page groups server, look-and-feel, custom message and login dialog settings. |
| [L-d930a31f6a](ui-pages.jsonl#L37) | Administration General Settings | Admin page for base URL, server name, date format, offline mode, folder download and trash can settings. |

### 9.2 Webhooks

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-291a29ce87](ui-pages.jsonl#L38) | Administration > General > Webhooks (New Webhook, Test) | Admin page to create a webhook with name, target URL, event types and repositories, with a Test button that sends a sample event. |
| [L-cbddfd12e0](ui-pages.jsonl#L62) | All Projects Integrations > Webhooks list | With All Projects selected, Platform > Integrations > Webhooks lists webhooks across projects with a Project column showing each one's project. |
| [L-38cfedfe7d](ui-pages.jsonl#L179) | Integrations > Webhooks > New Webhook (Custom toggle) | Platform UI form for creating a custom webhook globally or per project with name, description, target URL, method, proxy, events, resources, secrets, headers and payload. |
| [L-c28a45b3a9](ui-pages.jsonl#L180) | Integrations > Webhooks > New Webhook (Predefined) | Webhook creation form (global or per project) with Predefined toggle, name, description, target URL, proxy, events, resources, secrets, signing token, headers, Test and Create. |
| [L-227b528c5c](ui-pages.jsonl#L181) | Integrations > Webhooks > Troubleshooting tab | Lists the last event per webhook, drills into all events of a webhook, sorts by project and filters by status. |
| [L-e08a69dc1c](ui-pages.jsonl#L231) | Project-scoped Integrations > Webhooks list | With a project selected, Platform > Integrations > Webhooks lists only that project's webhooks; build webhooks can be project-scoped from Artifactory 7.122.2. |
| [L-0782d5a162](ui-pages.jsonl#L340) | Webhook event detail pane (Request/Response/Event/Error) | Per-event pane showing the sent request, receiver response headers/body/status, raw event and error message. |
| [L-51f542c606](ui-pages.jsonl#L341) | webhook Test button | The webhook UI Test button sends a dummy payload to the configured URL to check connectivity (backed by /event/api/v1/subscriptions/test). |

### 9.3 Outbound proxies

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-da81839e34](ui-pages.jsonl#L44) | Administration > Proxies > Configuration | Screen defining outbound HTTP proxies referenced by key. |
| [L-1daa099839](ui-pages.jsonl#L238) | Proxy Configuration page | Administration > Proxies > Configuration lists proxies with a New dialog (self-managed only). |

### 9.4 Certificates and keys

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-061e92495e](ui-pages.jsonl#L19) | Administration > Artifactory > Security > Certificates | Screen listing client SSL/TLS certificates with a New action taking an alias plus PEM content. |
| [L-9d7d9732f7](ui-pages.jsonl#L21) | Administration > Artifactory > Security > RSA Key Pairs | Admin page listing RSA key pairs with an Add New Key Pair form. |
| [L-ec1de4bb87](ui-pages.jsonl#L28) | Administration > Authentication Providers > Signing Keys | UI page managing keystore password, keystore upload, JAR signing key pairs and Debian signing keys. |
| [L-0828f6cc63](ui-pages.jsonl#L54) | Administration > Security > Keys Management | Dashboard with Signing Keys, Java Keystore, Public Keys and SSH Keys tabs listing key count, type, name, alias, resources and source (uploaded or Vault). |
| [L-55f05d925d](ui-pages.jsonl#L187) | Keys Management Public Keys Add Public Key | Admin enters an alias and pastes an armored public key into Certificate Key; it appears in the keys table. |
| [L-54af7361f0](ui-pages.jsonl#L188) | keys management public keys | Administration > Security > Keys Management > Public Keys lists GPG public keys deployed on Artifactory. |
| [L-99aefed4ea](ui-pages.jsonl#L288) | Security > Keys Management > Public Keys > Add Keys | Page where an admin uploads a PEM public key with an alias. |

### 9.5 Mail server

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-2650108570](ui-pages.jsonl#L192) | Mail Server settings page | Administration > General Management > Mail Server holds SMTP settings (self-managed only). |

### 9.6 Logs and support bundles

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-6b3dc4c9bf](ui-pages.jsonl#L11) | Admin > Service > Artifactory > System Logs | Log viewer showing system log including HA Node ID entry. |
| [L-a3338dee58](ui-pages.jsonl#L42) | Administration > Monitoring > Artifactory Logs | Log viewer for artifactory-service.log with pause, refresh and download. |
| [L-3c53027535](ui-pages.jsonl#L200) | Monitoring System Logs viewer | Administration > Monitoring > System Logs tails selected service/node/file with auto-refresh and pause (self-hosted). |
| [L-0666ffc2a7](ui-pages.jsonl#L298) | Support Zone | Self-hosted admin page that lists support bundles and lets admins create, download and delete them. |
| [L-d3d0e94a11](ui-pages.jsonl#L299) | System Logs page | Admin UI page to view and download system logs including the access log. |

### 9.7 Service status and storage monitoring

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-eb3ff169de](ui-pages.jsonl#L8) | Admin > Monitoring > Service Status | Shows a table of all cluster nodes and their service state. |
| [L-484c1d5e5e](ui-pages.jsonl#L198) | Monitoring Service Status page | Administration > Monitoring > Service Status lists microservices with URL, last heartbeat, node id, version, status, details and start time. |
| [L-97e792341e](ui-pages.jsonl#L199) | Monitoring Storage page | Administration > Monitoring > Storage shows binaries summary, file store usage and per-repository storage. |

### 9.8 Maintenance, backups and system import/export

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-a303cc6243](ui-pages.jsonl#L13) | Administration > Artifactory > Backups | Screen listing backup definitions with a New Backup action and a settings dialog. |
| [L-ef09ea30d3](ui-pages.jsonl#L17) | Administration > Artifactory > Import & Export > System | Self-hosted admin page for full-system export to and import from a server directory. |
| [L-42ced23562](ui-pages.jsonl#L18) | Administration > Artifactory > Maintenance | Self-managed page grouping garbage collection, quota, cached-artifact cleanup, virtual cleanup and storage actions. |
| [L-7e41854e87](ui-pages.jsonl#L81) | Artifactory Maintenance page | Administration > Artifactory > Maintenance holds garbage collection, quota and cleanup scheduling. |

### 9.9 Cleanup policies

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-99302a764b](ui-pages.jsonl#L10) | admin:retention-policies | Admin page for creating, running and viewing run history of retention policies. |
| [L-d31ed6faaa](ui-pages.jsonl#L277) | Retention Policies Cleanup page | Admin page with cleanup Policies and Runs tabs and Create Policy dropdown (Cleanup/Archive). |

### Deferred in original plan — AppTrust governance

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-8ac9494ece](ui-pages.jsonl#L3) | Activity Log (project level) | Activity log can be viewed scoped to a single project. |
| [L-cb2e319c95](ui-pages.jsonl#L64) | Application > Activity Log | Activity events table pre-filtered to the current project and application, hiding application/project columns and filters. |
| [L-616a728e90](ui-pages.jsonl#L65) | Application > Evaluations events table | Lists every policy evaluation for the application's versions with ID, version, lifecycle gate, decision, date and triggering user. |
| [L-2c8e6643d7](ui-pages.jsonl#L66) | Application > Resources Packages table | Lists bound packages with type icon, name, latest version and number of versions. |
| [L-d7fa794293](ui-pages.jsonl#L67) | Application Resources Versions table | Per package version shows VCS URL, branch and revision of the commit that produced it, with an unbind action. |
| [L-c42f8f0d3a](ui-pages.jsonl#L68) | Applications row menu Copy Application Key | Applications table row menu offers Copy Application Key. |
| [L-aaf0022f39](ui-pages.jsonl#L69) | Applications table Edit action | Edit from the row actions opens editable parameters with an Application Details review panel and Save Changes. |
| [L-ba102df4bc](ui-pages.jsonl#L100) | Blast Radius support window remaining label | Each impacted version shows days/versions left, Support window ended, or Support window not defined. |
| [L-f2de2aedb4](ui-pages.jsonl#L135) | compliance app progress summary | After save each application shows enabled/total rules progress bar and warn/fail counts. |
| [L-9f1411b415](ui-pages.jsonl#L136) | Compliance Catalog | Lists supported compliance frameworks and lets admins activate/deactivate them. |
| [L-fd354d43a3](ui-pages.jsonl#L140) | Create Application wizard 5 steps | Details, Auto-Promotion, Support Window, Owners, Labels with live summary panel. |
| [L-cd6eaf8681](ui-pages.jsonl#L149) | Edit Policy wizard | Lifecycle Policies row Edit opens a wizard to change scope, gate, action and description, with summary and Save Changes. |
| [L-b6729f35c1](ui-pages.jsonl#L151) | Evaluation Policy View | For an evaluation event lists policies with name and rule, decision, evaluated releasables count and triggered issues count. |
| [L-67bf35e275](ui-pages.jsonl#L221) | policy details panel | Row click opens a side panel with scope, rule definition, type, description and action. |
| [L-62631aacb5](ui-pages.jsonl#L222) | Policy Evaluation panel | Shows policy link, rule, decision with cause message, and per-releasable decisions and issue counts. |
| [L-e0576e5d5e](ui-pages.jsonl#L256) | Rego Playground Select/Load Template | Under Lifecycle Policies > Rego Playground the user picks an existing template and loads its Rego into the editor. |
| [L-09eb276112](ui-pages.jsonl#L257) | Rego Playground > Select Template | Lists templates with description, parameters, version, category and type, and Load Template puts its Rego in the editor. |
| [L-d2b9ded2cf](ui-pages.jsonl#L281) | rule details panel | Shows template configuration, parameter values, description, linked policies, creation date and creator. |
| [L-8d4587f7b7](ui-pages.jsonl#L294) | Stages Board PROD card runtime icon | Version cards in the PROD stage show a single runtime icon with hover text. |
| [L-a9449cd13e](ui-pages.jsonl#L301) | Template Configuration wizard | 3-step rule wizard: pick template (search/filter by type, version, category), set parameters, name/description. |
| [L-0fb63a7f0f](ui-pages.jsonl#L302) | template details and View Template Rego | Template row expands to show id, type, versions, description, category, parameters; Rego viewable. |
| [L-f86cc61144](ui-pages.jsonl#L310) | trusted badge on PROD version card | Released version card in PROD shows a trusted badge and result. |
| [L-ff9c9d8668](ui-pages.jsonl#L334) | version card ServiceNow icon | Version card shows change request created time and number via a ServiceNow icon. |
| [L-0e079aa1d3](ui-pages.jsonl#L337) | waiver request details panel | Opened by row click/eye icon (or View Request for approved ones) to show request details. |
| [L-4a4f9bc1f6](ui-pages.jsonl#L338) | Waiver Request from failed promotion summary | Failed promotion summary on the Lifecycle page offers a Waiver Request button opening a prefilled New Waiver Request form. |
| [L-039c14aa03](ui-pages.jsonl#L339) | Waivers table Revoke Request action | Row menu action with confirmation, available on Approved waivers to users with Manage Policies. |

### Deferred in original plan — deployment- and licence-level admin handled by OKD/GitOps, not the UI

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c77cc234bf](ui-pages.jsonl#L12) | Administration > Artifactory > Advanced > Config Descriptor | UI page to view and edit the raw global configuration descriptor. |
| [L-de5c37204f](ui-pages.jsonl#L14) | Administration > Artifactory > General > HTTP Settings | Reverse proxy settings page that generates a new Nginx/Apache configuration template; required after the 6-to-7 upgrade. |
| [L-a1315846e9](ui-pages.jsonl#L32) | Administration > General > HTTP Settings (reverse proxy generator) | Self-hosted-only screen where reverse proxy fields are filled in and a ready nginx/Apache snippet is downloaded. |
| [L-506b854f56](ui-pages.jsonl#L40) | Administration > Licenses | Admin page where license keys for all HA cluster nodes are added. |
| [L-5b0262eec3](ui-pages.jsonl#L191) | Log Analytics (Sumo Logic) settings | Admin screen under Artifactory > Advanced > Log Analytics with an Enable toggle and Sumo Logic connection state, client ID and secret. |
| [L-2236ff3c46](ui-pages.jsonl#L216) | Platform module > AI/ML | UI module that guides installation of AI/ML components once enabled. |
| [L-92d8e498d9](ui-pages.jsonl#L235) | Projects Migration list | Administration > Projects > Projects Migration lists migrations with search, column picker and a New Migration action. |

### Deferred in original plan — external authentication providers and OIDC integrations

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c2b7f42162](ui-pages.jsonl#L27) | Administration > Authentication > OAuth SSO | Page with general OAuth settings and a Providers list with a New button. |
| [L-ee5e904e23](ui-pages.jsonl#L29) | Administration > Authentication > SAML SSO | Lists SAML provider configurations with Add Settings, edit and delete and a global Enable SAML SSO toggle. |
| [L-cc75fdc37c](ui-pages.jsonl#L30) | Administration > Authentication > SCIM | Shows the copyable SCIM connector base URL, a token expiration selector, Generate/Copy Token and Revoke buttons. |
| [L-3c68892e30](ui-pages.jsonl#L33) | Administration > General Management > Manage Integrations (OpenID Connect tab) | Lists OIDC integrations with name, description, provider type, provider URL, mapping count; supports add/edit/delete and per-project filtering. |
| [L-376c5a5e1f](ui-pages.jsonl#L34) | Administration > General Management > Manage Integrations > OpenID Connect | Admin UI to create OIDC integrations (e.g. GitHub type) and their identity mappings. |
| [L-e02deba4d3](ui-pages.jsonl#L35) | Administration > General Management > Manage Integrations | Admin page listing configured integrations in tabs OpenID Connect, GitHub and External Applications. |
| [L-6dad1a7ab8](ui-pages.jsonl#L55) | Administration > Security > OpenID Connect | Admin page where OIDC provider integrations used by token exchange are configured. |
| [L-d11d8ae7c3](ui-pages.jsonl#L94) | Authentication Crowd / JIRA page | Admin page to configure Crowd/JIRA integration, test connection and sync groups. |
| [L-854807793f](ui-pages.jsonl#L95) | Authentication HTTP SSO page | Administration > Authentication > HTTP SSO page holds the HTTP SSO settings form (self-hosted only). |
| [L-dad4904c5c](ui-pages.jsonl#L96) | Authentication LDAP page | Administration > Authentication > LDAP lists LDAP settings and LDAP group settings with Add Settings and Add Group buttons. |
| [L-ec4253fb98](ui-pages.jsonl#L97) | Authentication Providers admin section | Admin section grouping OIDC, SAML, OAuth, SCIM, Entra ID, HTTP SSO, Crowd/Jira and LDAP providers. |
| [L-bc7e3814a0](ui-pages.jsonl#L193) | Manage Integrations page | Administration > General Management > Manage Integrations has OpenID Connect, GitHub and External Applications tabs. |
| [L-85c5c499e8](ui-pages.jsonl#L332) | Vault Connectors | Admin page under Security > Vault listing HashiCorp Vault connectors with their URLs and an Add Connector action. |

### Deferred in original plan — followers / storage-event e-mail notifications

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-644684a45f](ui-pages.jsonl#L75) | Artifact info tab Followers | Lists users following the item for storage event email notifications. |

### Deferred in original plan — multi-site platform topology

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-be15f837b3](ui-pages.jsonl#L7) | admin:license-buckets | Admin page for adding license buckets and attaching licenses to JPDs. |
| [L-87f792d046](ui-pages.jsonl#L9) | admin:registered-jpds | Platform management page listing registered JFrog Platform Deployments. |
| [L-e3a534076a](ui-pages.jsonl#L52) | Administration > Security > General > Connection details | UI location exposing the JFrog URL and join key for connecting new services. |
| [L-174a296bbe](ui-pages.jsonl#L58) | Administration > User Management > Settings > Federation | Screen for configuring Access Federation between JPDs. |
| [L-43f37d0f20](ui-pages.jsonl#L70) | Archive Storage Info panel | Global-only panel with total archive size, optimization percent, virtual and physical sizes. |
| [L-af2e175bcd](ui-pages.jsonl#L134) | Cold Storage Monitoring | Admin page showing archived binaries count/size, artifacts count/size, optimization ratio, and Archiving/Restoring tabs with policy filter, hide-blank-executions, execution id, date range, start time and status. |
| [L-4b04c510c6](ui-pages.jsonl#L143) | Dashboard Topology page | Map of registered JPDs with a per-JPD info panel and a bottom panel of health metrics; defaults to the home JPD. |
| [L-7d9b16c8d4](ui-pages.jsonl#L214) | Platform Deployments > Bindings > Cold Storage tab | Admin page listing live-cold bindings with single and bulk delete and confirmation dialog. |
| [L-a29303f53b](ui-pages.jsonl#L215) | Platform Deployments Bindings page | Admin page listing JPD bindings with add and delete actions. |
| [L-0daa250e92](ui-pages.jsonl#L276) | Retention Policies Archive page | Admin page with Policies, Runs and Restored tabs, archive search, and Archive Storage Info link. |
| [L-f0b0f88640](ui-pages.jsonl#L278) | Retention Policies list | Admin list of archive policies showing name, last execution status, last run time and next scheduled run, with view/edit, Trigger, Stop and Delete actions. |
| [L-8a31bb6bf5](ui-pages.jsonl#L287) | Security General Connection Details | Administration > Security > General > Connection Details shows the join key after re-entering the current password and clicking Unlock. |
| [L-39233b9e15](ui-pages.jsonl#L303) | Topology Access Federation view | Topology map can show access federation links with arrows indicating source and target and sync status. |
| [L-d219ac24b4](ui-pages.jsonl#L304) | Topology Deployment Bindings Archive tab | Lists archive bindings with Add Binding (source live, target cold), results and delete. |
| [L-f450ec1b75](ui-pages.jsonl#L305) | Topology JPD Services page | Administration > Topology > JPD Services lists registered platform deployments with + New platform deployments. |
| [L-ad6395ebc8](ui-pages.jsonl#L306) | Topology map view | Map of registered JPDs with service status and replication / access federation links between them; Enterprise license required. |
| [L-3354824345](ui-pages.jsonl#L307) | Topology Overview page | Topology Overview shows registered deployments with their services and status icons. |
| [L-4f62c3eb1e](ui-pages.jsonl#L326) | user-management:access-tokens:pairing-token | Access Tokens page option to generate a pairing token showing expiry, id and token value. |

### Deferred in original plan — release bundles v1, distribution and v1 bundle retention

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-8bbc2df293](ui-pages.jsonl#L259) | release bundle cleanup report and history | Admins can view a cleanup report and history of deleted bundle versions once retention policies are enabled. |
| [L-a100db47fc](ui-pages.jsonl#L322) | ui:release-bundles-cleanup-candidates | Admin-only Cleanup window on Received tab listing bundles by days or by versions. |
| [L-115ea2fb29](ui-pages.jsonl#L323) | ui:release-bundles-cleanup-history | Sortable, paginated history of keep-status changes and deletions. |
| [L-9ca041e0c4](ui-pages.jsonl#L324) | ui:release-bundles-distributable | Distributable tab for creating, distributing and tracking v1 bundles on the source. |

### Deferred in original plan — screens inside third-party tools

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-599ec6f899](ui-pages.jsonl#L99) | Bamboo Manage apps > JFrog Configuration > New JFrog Platform Configuration | Bamboo admin screen to define a server ID, platform URL and credentials, test the connection, and choose the CLI version or download repository. |
| [L-5a0479c017](ui-pages.jsonl#L174) | IDE extension sign-in page | The VS Code-family JFrog extension shows a sign-in page for platform URL and credentials. |
| [L-12929c6cc5](ui-pages.jsonl#L182) | Jenkins: Artifactory Release Promotion | Legacy job action that sets a build status and optionally copies or moves artifacts to a target repository (calls the build promotion API). |
| [L-cd00a0ad45](ui-pages.jsonl#L183) | Jenkins: Build and Release to Artifactory | Legacy job action that runs the release staging build with release and next-development versions. |
| [L-b57b28e057](ui-pages.jsonl#L184) | Jenkins: Enable Artifactory release management | Legacy job option enabling release staging for Maven or Gradle jobs. |
| [L-381470fd85](ui-pages.jsonl#L185) | JetBrains JFrog CI Integration settings | A settings page holds the build name pattern (wildcard supported) used to populate the CI view. |
| [L-2a633d2dcc](ui-pages.jsonl#L186) | JetBrains JFrog Global Configuration settings | In JetBrains IDEs, Settings > Other Settings > JFrog Global Configuration holds platform URL and credentials. |
| [L-3c5d00def6](ui-pages.jsonl#L194) | Manage Jenkins > System: JFrog Platform instances | Defines one or more JFrog Platform instances with server ID and credential reference. |
| [L-3e6cc61352](ui-pages.jsonl#L195) | Manage Jenkins > Tools: JFrog CLI installation | Defines a named CLI tool installed from JFrog releases, via an Artifactory generic remote proxying releases, or a manual binary path. |
| [L-2048321f5b](ui-pages.jsonl#L333) | Verify Extension code screen | After signing in, the browser asks for the code from JFrog-CLI and then shows a successful login message. |
| [L-ddeebd0884](ui-pages.jsonl#L336) | Visual Studio JFrog window | View > Other Windows > JFrog shows a dependency tree with component details (name, version, type, licenses, top severity) and issue details. |

### Deferred in original plan — security/scanning, curation, catalog and runtime

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-b18ad40d3a](ui-pages.jsonl#L50) | Administration > Runtime > Cluster Management (Install Runtime wizard) | Wizard with provider and cluster name that shows sensor deploy snippet containing registrationToken. |
| [L-42e3b6d39e](ui-pages.jsonl#L51) | Administration > Runtime > Cluster Management | Page with Connect your runtime environment action and a Cloud Connectors table. |
| [L-17834bd1dc](ui-pages.jsonl#L98) | Auto-PR tab | Platform tab configuring Frogbot auto fix PR/MR creation, grouping and templates. |
| [L-63856a9d8e](ui-pages.jsonl#L120) | Builds overview Recurring Issues tab | Lists issues recurring across build versions, sortable by severity, applicability and recurrence duration. |
| [L-8981fcb550](ui-pages.jsonl#L125) | Catalog dependencies graph view | Package details render a dependency tree graph showing risk propagation. |
| [L-1b2f686d7f](ui-pages.jsonl#L126) | Catalog dependencies table view | Package details list direct and indirect dependencies in a table. |
| [L-33d546bdf2](ui-pages.jsonl#L127) | Catalog Labels management | Catalog Package/Version > Labels lets users add labels and assign them to packages. |
| [L-c1715c282e](ui-pages.jsonl#L128) | Catalog Labels page | Page listing all catalog labels with create, edit (including scope), add packages and remove-from-version actions. |
| [L-73d9516aa1](ui-pages.jsonl#L129) | Catalog License Settings page | Catalog > License Settings lists custom licenses with created date, creator, modified, expiration and package count. |
| [L-84332490cb](ui-pages.jsonl#L130) | Catalog licensing information | Package details show OSS licenses. |
| [L-35708b2ee6](ui-pages.jsonl#L131) | Catalog OpenSSF score | Package details show an OpenSSF scorecard rating. |
| [L-fc225621c5](ui-pages.jsonl#L132) | Catalog package view per ecosystem | Catalog UI and API expose package information for curated ecosystems, with Docker Hub API-only and Maven/ChainGuard UI-only. |
| [L-8240c04f37](ui-pages.jsonl#L139) | Create a Jira Ticket dialog | Dialog with profile, auto-filled issue type, labels, selectable affected components, auto title, read-only description and user comment. |
| [L-4c94407ce3](ui-pages.jsonl#L167) | Frogbot Configuration Auto-Fix tab | A tab of the Frogbot Configuration drawer configures automatic fix PRs per workspace. |
| [L-4f4a5ab3b8](ui-pages.jsonl#L168) | Frogbot integration View Pull Requests tab | Shows per-repo whether the setup PR merged or failed, linking to the GitHub commit. |
| [L-693eb7d81f](ui-pages.jsonl#L172) | GraphQL Playground | Integrations > GraphQL Playground lets users explore the OneModel schema and run Catalog queries in the UI. |
| [L-2af8744252](ui-pages.jsonl#L189) | Live Assessment image detailed view | Selecting an image opens a detail panel with CVE widgets, clusters count, registry, repo path, providers, owners, build and deployer info. |
| [L-a0fae546d2](ui-pages.jsonl#L190) | Live Assessment image tag Clusters tab | Within an image tag detail view, a Clusters tab lists the clusters hosting workloads that run the image. |
| [L-37971103c8](ui-pages.jsonl#L196) | Manage Workspaces view | From a Git repository row action, a Manage Workspaces view allows adding, renaming and deleting workspaces. |
| [L-066b2704b0](ui-pages.jsonl#L205) | On-Demand tag and See All tabs | On-demand packages carry an On-Demand tag and the See All page separates Public Catalog and On-Demand Catalog tabs. |
| [L-c7d084e808](ui-pages.jsonl#L223) | PR Decorations tab | Platform UI tab where PR decoration behavior is configured. |
| [L-47e7159860](ui-pages.jsonl#L262) | Remediation Requests page | Lists ZTR events per request. |
| [L-5894052381](ui-pages.jsonl#L263) | Remediation Requests | A view lists per-request remediation events with candidate version scoring. |
| [L-aa8390863c](ui-pages.jsonl#L282) | Runtime Cluster Detailed View | Shows a cluster's nodes and per-node sensor status (not available in controller-only mode). |
| [L-a57fe055e2](ui-pages.jsonl#L283) | Runtime Cluster Inventory | Lists monitored clusters and their status once a controller is installed. |
| [L-97b31ce4a9](ui-pages.jsonl#L284) | Runtime Cluster Management | Runtime Cluster Management lets users install sensors, connect agentless providers, and view clusters, nodes and sensor health. |
| [L-ca41df99fc](ui-pages.jsonl#L285) | Runtime Live Assessment page | Shows where an artifact is running and its associated security risks. |
| [L-b86d1cdc4e](ui-pages.jsonl#L286) | Runtime Live Assessment | Runtime > Live Assessment inspects running images and workloads, optionally project-scoped. |
| [L-dd04f0a7c6](ui-pages.jsonl#L300) | System Messages - Retry Messages tab | Admin tab showing counts of retry messages per selected process. |
| [L-01eaed4a07](ui-pages.jsonl#L335) | View Pull Requests status page | Shows per-repo PR status (Merged / Approve Pull Request) and token expiry or kept-secret message. |
| [L-523f54b963](ui-pages.jsonl#L351) | catalog packages overview | No exact client match · Catalog UI landing page listing packages. |

### Deferred in original plan — Workers, user plugins and the GraphQL playground

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-803b60a573](ui-pages.jsonl#L26) | Administration > Artifactory Settings > User Plugins | Lists installed plugins with type, version and status and offers a reload button. |
| [L-65128e7edf](ui-pages.jsonl#L59) | Administration Workers page new worker | Administration > Workers offers New Event Driven Worker, an event catalog and a Start with Skeleton option. |
| [L-4ad5ee5bed](ui-pages.jsonl#L60) | Administration > Workers | Admin tab for managing Workers, visible once a Worker service is connected. |
| [L-d184e46a74](ui-pages.jsonl#L177) | Integrations > GraphQL Playground | Platform UI page for exploring the OneModel schema and running queries. |
| [L-741f3a4298](ui-pages.jsonl#L178) | Integrations overview categories | Landing page grouping integrations into GitHub, platform (HashiCorp, Jira, PagerDuty), build, JFrog CLI, MCP server and legacy plugins. |
| [L-5ad78e37a1](ui-pages.jsonl#L197) | Metadata GraphiQL playground | Browser GraphiQL UI under the metadata query path for exploring the schema and testing queries. |
| [L-87ef0bbc65](ui-pages.jsonl#L342) | Worker run detail | A run opens a view with Summary, Logs and States tabs. |
| [L-d66a49a121](ui-pages.jsonl#L343) | worker testing pane | Editable JSON payload with Run button showing Execution Results, Execution Logs and Metrics (runtime, memory, CPU) tabs. |
| [L-a4a8d51b07](ui-pages.jsonl#L344) | Worker Troubleshooting Run History | Per-worker tab listing runs with name, project, status (incl. backoff-stopped), event, duration, last triggered by/at, and a Rerun action. |
| [L-e3a0cc980c](ui-pages.jsonl#L345) | worker TypeScript editor with autocompletion | In-browser TypeScript editor with autocomplete for worker scripts. |
| [L-0e144e776f](ui-pages.jsonl#L346) | Worker warning icon | Workers list shows a warning icon with reason on hover for backoff or other warnings; warnings can be dismissed and multiple viewed in a dialog. |
| [L-a4150a6f1c](ui-pages.jsonl#L347) | Workers Configured tab | Administration > Workers Configured tab lists workers with Enabled, Name, Description, Project, Type and Run columns. |
| [L-ac4b6f8682](ui-pages.jsonl#L348) | Workers list and editor | UI lists configured workers with search, view, edit, enable/disable and delete, plus a TypeScript editor with autocompletion. |
| [L-919f951377](ui-pages.jsonl#L349) | Workers type tiles | Platform UI groups worker creation into Event-driven, HTTP-triggered and Scheduled tiles. |

## API (682)

### Access Federation API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-4699c05ba5](api-endpoints.jsonl#L27) | DELETE /access/api/v1/system/federation/{serverName} | No exact client match |
| [L-1b43647c1a](api-endpoints.jsonl#L119) | GET /access/api/v1/system/federation | No exact client match |
| [L-58e904f51a](api-endpoints.jsonl#L120) | GET /access/api/v1/system/federation/{serverName} | No exact client match |
| [L-be9d36c538](api-endpoints.jsonl#L389) | PATCH /access/api/v1/system/federation/{serverName} | No exact client match |
| [L-79ed3d5ef9](api-endpoints.jsonl#L425) | POST /access/api/v1/system/federation | No exact client match |
| [L-5f76e5fc72](api-endpoints.jsonl#L426) | POST /access/api/v1/system/federation/validate_server | No exact client match |
| [L-b8d6283647](api-endpoints.jsonl#L630) | PUT /access/api/v1/system/federation/{serverName}/full_broadcast | No exact client match |

### Access Tokens API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-998ee6e5c9](api-endpoints.jsonl#L28) | DELETE /access/api/v1/tokens/revoke | Client match |
| [L-19f0628ed6](api-endpoints.jsonl#L29) | DELETE /access/api/v1/tokens/{tokenId} | Client match |
| [L-223205f421](api-endpoints.jsonl#L82) | GET /access/api/v1/config/token/default_expiry | Client match |
| [L-35d06b1399](api-endpoints.jsonl#L122) | GET /access/api/v1/tokens | Client match |
| [L-1906ae6401](api-endpoints.jsonl#L123) | GET /access/api/v1/tokens/{tokenId} | No exact client match |
| [L-2852a682a4](api-endpoints.jsonl#L422) | POST /access/api/v1/service_trust/pairing/{useCase} | No exact client match |
| [L-7046b7bd5c](api-endpoints.jsonl#L427) | POST /access/api/v1/tokens | Client match |
| [L-3fdf544932](api-endpoints.jsonl#L611) | PUT /access/api/v1/config/token/default_expiry | No exact client match |

### artifactory

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-4e505cb8fe](api-endpoints.jsonl#L43) | docker-delete-multiarch-tag | Client match · Deletes a multi-architecture tag together with all its per-platform sub-manifests given dockerRepository and tag in a JSON body. |
| [L-214d694b68](api-endpoints.jsonl#L169) | docker-auth-config-snippet | No exact client match · Returns a ready-made docker config.json auth block containing base64 credentials for the caller. |
| [L-fdb2c09c9d](api-endpoints.jsonl#L174) | federation migration status | No exact client match · Returns MIGRATION_STARTED, MIGRATING_EVENTS_TO_RTFS, MIGRATION_COMPLETED, COMPLETED_WITH_ERRORS, or a not-configured message. |
| [L-4c9d47df28](api-endpoints.jsonl#L175) | federation service enablement status | No exact client match · Returns whether the federation service is enabled, read from shared database so it looks identical on all HA nodes. |
| [L-a97e42de2d](api-endpoints.jsonl#L186) | npm legacy auth config | Client match · Returns _auth/email/always-auth lines for the calling user so clients can build an .npmrc. |
| [L-18e731006a](api-endpoints.jsonl#L236) | get group | No exact client match · Returns the group definition, used to verify creation. |
| [L-a36936cd12](api-endpoints.jsonl#L288) | repositories-v3-list | Client match · Lists repositories with rclass plus a federated flag, filterable with federated=true or false. |
| [L-88ed45bb1e](api-endpoints.jsonl#L289) | repositories-v3-batch | No exact client match · Batch repository read that also reports the federated flag per repository. |
| [L-e638e35eca](api-endpoints.jsonl#L309) | ui-federation-connection-states | No exact client match · UI API returning per-connection source, target, latency and queued event counts for a repo. |
| [L-d97290dee9](api-endpoints.jsonl#L310) | ui-federation-state-list | No exact client match · UI API returning the full list of federation member states. |
| [L-0ffb6d787c](api-endpoints.jsonl#L311) | ui-federation-state-summary | No exact client match · UI API returning summary tile counts of federation states. |
| [L-7b7a7b2391](api-endpoints.jsonl#L363) | RTFS open metrics | No exact client match · Prometheus-format jfrtfs_* metrics exposed by the federation service. |
| [L-72165c4e14](api-endpoints.jsonl#L364) | RTFS liveness probe | No exact client match · Returns 200 while the federation service process is alive. |
| [L-5510ce5b18](api-endpoints.jsonl#L365) | RTFS readiness probe | No exact client match · Returns success once the federation service has its database and configuration loaded. |
| [L-018d631f01](api-endpoints.jsonl#L367) | RTFS active check | No exact client match · Indicates whether the federation service is active. |
| [L-56ea6337bb](api-endpoints.jsonl#L368) | federation connection states | No exact client match · Returns metadata event connections for a federated repo. |
| [L-f4337347f3](api-endpoints.jsonl#L369) | federation member binary tasks | No exact client match · Returns binary task counts for a member given by url query param. |
| [L-e67539e963](api-endpoints.jsonl#L370) | federation status list | No exact client match · Returns federated repos with members and status. |
| [L-cf3cde4393](api-endpoints.jsonl#L371) | federation status summary | No exact client match · Returns counts of federated repos per status category. |
| [L-77c36845bf](api-endpoints.jsonl#L374) | federated URL lookup | No exact client match · Returns the local platform's federated URL. |
| [L-49c4accbaa](api-endpoints.jsonl#L445) | restore legacy HF layout | Gated client match · With repoKey and packageType=HuggingFaceML query params, restores the snapshot taken before layout migration and returns a 200 message. |
| [L-e0dd359c14](api-endpoints.jsonl#L482) | federation-replace-member-url | No exact client match · Updates the receiving member's record of another member's base URL given oldBaseUrl and newBaseUrl. |
| [L-b53ae14627](api-endpoints.jsonl#L483) | create full sync file | No exact client match · On the remote member, writes a file list for a federated repository to a chosen repository and path named <repoKey>_fullsync_result, given repoKey, targetRepo and path in the body. |
| [L-8d37f37b17](api-endpoints.jsonl#L485) | gems update index | No exact client match · Incrementally updates spec index files if needed. |
| [L-aca16d3e37](api-endpoints.jsonl#L519) | retention-policy-create | No exact client match · Creates a retention (cleanup) policy from a JSON definition. |
| [L-e5cf18c391](api-endpoints.jsonl#L520) | retention-policy-execute | No exact client match · Runs a named retention policy immediately; dryRun=true only reports candidates. |
| [L-2352514b36](api-endpoints.jsonl#L572) | npm strict layout convert | No exact client match · Starts the strict layout conversion of an npm local repo; requires Manage permission. |
| [L-82d140f883](api-endpoints.jsonl#L573) | npm strict layout resume | No exact client match · Resumes a cancelled or failed strict layout conversion from where it stopped. |
| [L-7d525bb4d8](api-endpoints.jsonl#L599) | federation service token exchange | No exact client match · The federation service trades a deployment master token for a short-lived access token limited to an operation scope. |
| [L-26beec5759](api-endpoints.jsonl#L666) | create or replace group | No exact client match · Creates a group, or replaces it when it already exists. |
| [L-2483ccda20](api-endpoints.jsonl#L681) | set federation priority | No exact client match · Sets priorityLevel HIGH or STANDARD for a federated repo. |

### Artifactory System API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-32365b709f](api-endpoints.jsonl#L58) | DELETE /artifactory/api/system/licenses | No exact client match |
| [L-40d106b176](api-endpoints.jsonl#L60) | DELETE /artifactory/api/system/support/bundle/{bundleId} | Client match |
| [L-6ae17b3860](api-endpoints.jsonl#L250) | GET /artifactory/api/system | No exact client match |
| [L-d41467c076](api-endpoints.jsonl#L251) | GET /artifactory/api/system/configuration | Gated client match |
| [L-86935f9496](api-endpoints.jsonl#L252) | GET /artifactory/api/system/configuration/reverseProxy/nginx | No exact client match |
| [L-a1be02bbd1](api-endpoints.jsonl#L253) | GET /artifactory/api/system/configuration/webServer | No exact client match |
| [L-ecf04220ad](api-endpoints.jsonl#L255) | GET /artifactory/api/system/license | No exact client match |
| [L-395e4d5052](api-endpoints.jsonl#L256) | GET /artifactory/api/system/licenses | No exact client match |
| [L-a7185afc15](api-endpoints.jsonl#L257) | GET /artifactory/api/system/locks | No exact client match |
| [L-638fce8c37](api-endpoints.jsonl#L258) | GET /artifactory/api/system/locks/local | No exact client match |
| [L-1d54e77e73](api-endpoints.jsonl#L261) | GET /artifactory/api/system/ping | Client match |
| [L-a4d9a63a45](api-endpoints.jsonl#L267) | GET /artifactory/api/system/support/bundle/{bundleId} | No exact client match |
| [L-e8dfcef232](api-endpoints.jsonl#L268) | GET /artifactory/api/system/support/bundle/{bundleId}/archive | Gated client match |
| [L-88315991b6](api-endpoints.jsonl#L269) | GET /artifactory/api/system/support/bundles | Client match |
| [L-014bef6f97](api-endpoints.jsonl#L270) | GET /artifactory/api/system/version | Client match |
| [L-97d5772bb1](api-endpoints.jsonl#L277) | GET /artifactory/api/v1/system/liveness | No exact client match |
| [L-c51afbd4cd](api-endpoints.jsonl#L278) | GET /artifactory/api/v1/system/readiness | Client match |
| [L-6ea8c34a2c](api-endpoints.jsonl#L398) | PATCH /artifactory/api/system/configuration | Gated client match |
| [L-a3f4684d89](api-endpoints.jsonl#L493) | POST /artifactory/api/metadata_server/reindex | No exact client match |
| [L-4c8000e008](api-endpoints.jsonl#L545) | POST /artifactory/api/system/configuration | No exact client match |
| [L-fc4103dd55](api-endpoints.jsonl#L546) | POST /artifactory/api/system/configuration/webServer | No exact client match |
| [L-89e83d17ba](api-endpoints.jsonl#L550) | POST /artifactory/api/system/license | No exact client match |
| [L-7185bfe6e3](api-endpoints.jsonl#L551) | POST /artifactory/api/system/licenses | No exact client match |
| [L-f08a0433eb](api-endpoints.jsonl#L552) | POST /artifactory/api/system/migration/sha2/start | No exact client match |
| [L-1a44e6b405](api-endpoints.jsonl#L553) | POST /artifactory/api/system/migration/sha2/stop | No exact client match |
| [L-ca12572808](api-endpoints.jsonl#L562) | POST /artifactory/api/system/support/bundle | Gated client match |
| [L-a2e6efddfa](api-endpoints.jsonl#L563) | POST /artifactory/api/system/verifyconnection | Gated client match |
| [L-fa28d99300](api-endpoints.jsonl#L672) | PUT /artifactory/api/system/configuration/baseUrl | Gated client match |

### AWS IAM API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-765f4a1492](api-endpoints.jsonl#L9) | DELETE /access/api/v1/aws/iam_role/{username} | No exact client match |
| [L-204d8a5779](api-endpoints.jsonl#L77) | GET /access/api/v1/aws/iam_role/{username} | No exact client match |
| [L-be8547d89e](api-endpoints.jsonl#L607) | PUT /access/api/v1/aws/iam_role | No exact client match |

### Crowd API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c5976ee626](api-endpoints.jsonl#L83) | GET /access/api/v1/crowd | No exact client match |
| [L-81906f4cf5](api-endpoints.jsonl#L612) | PUT /access/api/v1/crowd | No exact client match |

### Environments API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-ea0dad4599](api-endpoints.jsonl#L10) | DELETE /access/api/v1/environments/{environmentName} | No exact client match |
| [L-ec594c557c](api-endpoints.jsonl#L19) | DELETE /access/api/v1/projects/{projectKey}/environments/{environmentName} | Client match |
| [L-ca1e5dccc9](api-endpoints.jsonl#L84) | GET /access/api/v1/environments | No exact client match |
| [L-d43036a2f7](api-endpoints.jsonl#L99) | GET /access/api/v1/projects/{projectKey}/environments | Client match |
| [L-c3f2d8c69c](api-endpoints.jsonl#L402) | POST /access/api/v1/environments | No exact client match |
| [L-88a5c6ec09](api-endpoints.jsonl#L403) | POST /access/api/v1/environments/{environmentName}/rename | No exact client match |
| [L-18ff769818](api-endpoints.jsonl#L415) | POST /access/api/v1/projects/{projectKey}/environments | Client match |
| [L-ebc61685fc](api-endpoints.jsonl#L416) | POST /access/api/v1/projects/{projectKey}/environments/{environmentName}/rename | Client match |

### Evaluation Service API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-29df5ae3da](api-endpoints.jsonl#L316) | GET /evaluation/api/v1/evaluations | No exact client match |

### Global Roles API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-43e0252b72](api-endpoints.jsonl#L23) | DELETE /access/api/v1/roles/{role} | Client match |
| [L-fd80a28068](api-endpoints.jsonl#L106) | GET /access/api/v1/roles | Client match |
| [L-7f6e021b10](api-endpoints.jsonl#L107) | GET /access/api/v1/roles/{role} | Client match |
| [L-62f79cc1b9](api-endpoints.jsonl#L418) | POST /access/api/v1/roles | Client match |
| [L-538f2fc64e](api-endpoints.jsonl#L625) | PUT /access/api/v1/roles/{role} | Client match |

### governance

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-12df752a4a](api-endpoints.jsonl#L1) | Assign tag to RBv2 version | From 7.110.1 a call sets a descriptive tag on an RBv2 version. |
| [L-6e8b503f37](api-endpoints.jsonl#L2) | Delete RBv2 version tag | From 7.126.0 a dedicated call removes the tag from an RBv2 version. |
| [L-12743d4103](api-endpoints.jsonl#L3) | Evidence REST search and get-by-id | From 7.129.1 evidence can be searched and fetched by ID through REST, and by ID via GraphQL. |
| [L-332226d57f](api-endpoints.jsonl#L4) | Get all RBv2 cleanup policies | From 7.139.1 a call lists RBv2 cleanup policies per project or system-wide. |
| [L-5ec79edc7d](api-endpoints.jsonl#L5) | Prepare evidence for signing | From 7.129.1 a call turns a predicate (plus optional markdown) into an unsigned in-toto payload to sign client-side. |
| [L-e8e8bdc451](api-endpoints.jsonl#L6) | Promotions containing artifact | From 7.106.2 a call returns RBv2 promotions that include a given artifact. |
| [L-d269427224](api-endpoints.jsonl#L7) | RBv2 versions by artifact and by environment | From 7.107.1 calls list RBv2 versions containing a given artifact or sitting in a given environment/stage. |
| [L-c8d2cb63a9](api-endpoints.jsonl#L8) | Unexpire password single user removed | The unexpire-password-for-one-user call no longer exists in the REST API or the UI. |
| [L-e2955c98a0](api-endpoints.jsonl#L52) | Delete group (deprecated) | No exact client match · Classic group delete scheduled for removal; Access v2 groups API replaces it. |
| [L-d215c2b0a3](api-endpoints.jsonl#L54) | Delete permission target (deprecated) | No exact client match · Classic permission-target delete scheduled for removal; Access permissions API replaces it. |
| [L-f063d6d666](api-endpoints.jsonl#L137) | Composer 1.x /p API and V1 index removal | No exact client match · Composer v1 /p metadata API and V1 indexing for local repos are slated for removal in December 2026. |
| [L-8b79981f5a](api-endpoints.jsonl#L138) | RubyGems dependency API removed for local repos | No exact client match · From 1 Mar 2024 local RubyGems repos no longer answer the legacy dependency API; clients must use the compact index. |
| [L-d79313fd99](api-endpoints.jsonl#L139) | NuGet V2 GetUpdates deprecated | No exact client match · From 7.49.3 the NuGet V2 GetUpdates() and GetUpdates()/$count calls are deprecated (end Q1 2023); /search is the alternative. |
| [L-9ed6d8c5e5](api-endpoints.jsonl#L140) | Edge RB APIs return RBv2 (type=target) | No exact client match · From 7.146.0 the edge release-bundle list, versions, version detail and status calls with type=target also return RBv2 versions. |
| [L-c7cf31d3bc](api-endpoints.jsonl#L241) | Get permission targets (deprecated) | No exact client match · Classic permission-target list endpoint scheduled for removal; Access permissions API replaces it. |
| [L-2761cd7775](api-endpoints.jsonl#L243) | Get tokens (deprecated) | No exact client match · Classic token list endpoint scheduled for removal; Access tokens API replaces it. |
| [L-c172e398ac](api-endpoints.jsonl#L263) | Get security configuration (deprecated) | Gated client match · Classic security-config read endpoint scheduled for removal on the same schedule. |
| [L-27921f7724](api-endpoints.jsonl#L373) | ui/repos/simple browsing path deprecated | No exact client match · From 7.17.0 the native browser replaces the per-repo ui/repos/simple path, which should no longer be used. |
| [L-68cc8c53c6](api-endpoints.jsonl#L531) | Revoke token (deprecated) | No exact client match · Classic token revoke endpoint scheduled for removal; Access tokens API replaces it. |
| [L-55f953019d](api-endpoints.jsonl#L534) | Unlock locked-out user (deprecated) | No exact client match · Classic unlock endpoint scheduled for removal; Access users API replaces it. |
| [L-1286519b65](api-endpoints.jsonl#L535) | Change password (deprecated) | Gated client match · Classic change-password endpoint scheduled for removal; Access users API replaces it. |
| [L-2a0dd2c84d](api-endpoints.jsonl#L537) | Expire password single user (deprecated) | No exact client match · Classic endpoint deprecated since 7.161.5; removed on SaaS 30 Jan 2027, flag-disabled in the January and removed in the April self-managed release; Access API replaces it. |
| [L-f2ed2d5edf](api-endpoints.jsonl#L538) | Expire password all users (deprecated) | No exact client match · Classic endpoint on the same removal schedule as the other Artifactory security APIs (SaaS 30 Jan 2027). |
| [L-e7b74b1530](api-endpoints.jsonl#L556) | Save security configuration (deprecated) | No exact client match · Classic security-config save endpoint scheduled for removal (SaaS 30 Jan 2027, self-managed April release). |
| [L-ce57eab74f](api-endpoints.jsonl#L665) | Set password expiration policy (deprecated) | Gated client match · Classic password-policy endpoint scheduled for removal; Access configuration replaces it. |

### Groups API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c5c05472d2](api-endpoints.jsonl#L31) | DELETE /access/api/v2/groups/{name} | Client match |
| [L-e7332a4c2a](api-endpoints.jsonl#L125) | GET /access/api/v2/groups | Client match |
| [L-18b1b2c1c9](api-endpoints.jsonl#L126) | GET /access/api/v2/groups/{name} | Client match |
| [L-28515f6eaa](api-endpoints.jsonl#L390) | PATCH /access/api/v2/groups/{name} | Client match |
| [L-85a27e30f2](api-endpoints.jsonl#L391) | PATCH /access/api/v2/groups/{name}/members | Client match |
| [L-38870616f9](api-endpoints.jsonl#L429) | POST /access/api/v2/groups | Client match |
| [L-0916862d4e](api-endpoints.jsonl#L632) | PUT /access/api/v2/groups/{name} | No exact client match |

### HTTP SSO API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-4e510afaab](api-endpoints.jsonl#L85) | GET /access/api/v1/httpsso | No exact client match |
| [L-ac9a611345](api-endpoints.jsonl#L613) | PUT /access/api/v1/httpsso | No exact client match |

### install

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-1a69b725c1](api-endpoints.jsonl#L308) | RTFS liveness (legacy path) | No exact client match · Older-version path that returns 200 when the Federation Service is running. |
| [L-73c9aaf515](api-endpoints.jsonl#L314) | Catalog app health | No exact client match · Returns JSON with status, db_connection_working and entitlement flags (entitled_for_catalog, has_central_token). |
| [L-4ad9671d8a](api-endpoints.jsonl#L359) | router system health | Client match · Returns per-service health with status HEALTHY once the platform has started. |
| [L-c67b9ad748](api-endpoints.jsonl#L360) | router liveness | No exact client match · Returns JSON code OK when the router container is alive. |
| [L-78e9ff8197](api-endpoints.jsonl#L361) | Router readiness check | No exact client match · Returns HTTP 200 with code OK when the platform behind the router is ready. |
| [L-ce22e75a53](api-endpoints.jsonl#L362) | router topology health | No exact client match · Router endpoint (local port 8046) listing registered service nodes and health, used to confirm catalog nodes joined. |
| [L-9399556c8e](api-endpoints.jsonl#L400) | Toggle MCP beta tools | No exact client match · Updates beta_tools_approved on the existing ACTIVATED integration in place without new OAuth client; effective on next tool listing or call. |

### integrations

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-1aa2110d46](api-endpoints.jsonl#L55) | Delete User (deprecated) | No exact client match · Legacy removal of a user; replaced by DELETE /access/api/v2/users/{username}. |
| [L-06075e0757](api-endpoints.jsonl#L127) | Get group members | No exact client match · Returns the member list of a platform group, used to verify Crossplane GroupMembers state. |
| [L-433382bfed](api-endpoints.jsonl#L235) | Get Groups (deprecated) | No exact client match · Legacy group listing; replaced by GET /access/api/v2/groups. |
| [L-1b1393270b](api-endpoints.jsonl#L245) | Get Users (deprecated) | Client match · Legacy list of users with name, URI and realm; replaced by GET /access/api/v2/users. |
| [L-61de0705c8](api-endpoints.jsonl#L249) | Folder Sync (deprecated) | No exact client match · Pro-only no-content download of everything under a remote folder with progress, mark, delete, overwrite (never/force) and timeout options, returning text progress marks. |
| [L-9cac812015](api-endpoints.jsonl#L372) | Web login URL with jfClientSession, jfClientName, jfClientCode | No exact client match · The CLI directs the browser to /ui/login with client session, client name JFrog-CLI and client code query params to start the CLI login session. |
| [L-9e8fdafd3b](api-endpoints.jsonl#L505) | Pull/Push Replication (deprecated) | No exact client match · Pro-only on-demand pull or push replication of a path with optional url, username, password, properties, delete and proxy fields. |
| [L-15dc0db20e](api-endpoints.jsonl#L527) | Update Group (deprecated) | No exact client match · Legacy partial group update; replaced by PATCH /access/api/v2/groups/{name}. |
| [L-f1ed40836d](api-endpoints.jsonl#L540) | Update User (deprecated) | No exact client match · Legacy partial update of a user; replaced by PATCH /access/api/v2/users/{username}. |
| [L-a3351a06d0](api-endpoints.jsonl#L597) | Metadata GraphQL API (deprecated) | No exact client match · Bearer-token GraphQL endpoint on the metadata service for querying packages, versions and files. |
| [L-e7223d27f5](api-endpoints.jsonl#L634) | Replace user (Access v2) | No exact client match · Replaces an existing user's definition with the JSON body supplied. |
| [L-a45386c9f3](api-endpoints.jsonl#L670) | Create or Replace User (deprecated) | No exact client match · Legacy creation or full replacement of a user; replaced by POST /access/api/v2/users. |
| [L-ccf08055d4](api-endpoints.jsonl#L679) | Update webhook secret value | Client match · Admin call with a text/plain body that replaces one secret's value on an existing webhook subscription. |

### JFConnect API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-93d9e95dd0](api-endpoints.jsonl#L326) | GET /jfconnect/api/v1/offline/start_register | No exact client match |
| [L-91172c61c7](api-endpoints.jsonl#L327) | GET /jfconnect/api/v1/system/jpd_id | No exact client match |
| [L-19cd879771](api-endpoints.jsonl#L328) | GET /jfconnect/api/v1/system/liveness | No exact client match |
| [L-318b46564a](api-endpoints.jsonl#L329) | GET /jfconnect/api/v1/system/readiness | No exact client match |
| [L-1987f2ac26](api-endpoints.jsonl#L330) | GET /jfconnect/api/v1/system/service_id | No exact client match |
| [L-c1f1f47c5d](api-endpoints.jsonl#L589) | POST /jfconnect/api/v1/offline/register | No exact client match |

### JFrog Artifactory Artifacts & Storage API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-89b784e23b](api-endpoints.jsonl#L56) | DELETE /artifactory/api/storage/{repoKey}/{itemPath} | Client match |
| [L-a79b8c1466](api-endpoints.jsonl#L68) | DELETE /artifactory/{repoKey}/{filePath} | Client match, source only |
| [L-7f11bf0381](api-endpoints.jsonl#L145) | GET /artifactory/api/archive/download/{repoKey}/{path} | No exact client match |
| [L-54d559c7d9](api-endpoints.jsonl#L170) | GET /artifactory/api/download/{repoKey}/{filePath} | No exact client match |
| [L-4eea8b329c](api-endpoints.jsonl#L183) | GET /artifactory/api/gems/{repoName}/api/v1/versions/{gemName} | No exact client match |
| [L-3780d41908](api-endpoints.jsonl#L247) | GET /artifactory/api/storage/{repoKey}/{itemPath} | Client match |
| [L-b0f269e607](api-endpoints.jsonl#L248) | GET /artifactory/api/storageinfo | Client match |
| [L-747eecc42e](api-endpoints.jsonl#L266) | GET /artifactory/api/system/storage/prune/status | Client match |
| [L-4360a43216](api-endpoints.jsonl#L271) | GET /artifactory/api/tasks | Client match |
| [L-4db27dc395](api-endpoints.jsonl#L275) | GET /artifactory/api/v1/metrics | No exact client match |
| [L-15369713aa](api-endpoints.jsonl#L276) | GET /artifactory/api/v1/metrics/application | No exact client match |
| [L-f0f15898d6](api-endpoints.jsonl#L312) | GET /artifactory/{repoKey}/{archivePath}!/{entryPath} | No exact client match |
| [L-de8e6ac831](api-endpoints.jsonl#L313) | GET /artifactory/{repoKey}/{filePath} | Client match |
| [L-81d850739f](api-endpoints.jsonl#L397) | PATCH /artifactory/api/metadata/{repoKey}/{itemPath} | Client match |
| [L-7da5885ef1](api-endpoints.jsonl#L441) | POST /artifactory/api/archive/buildArtifacts | Client match |
| [L-a98970bb4e](api-endpoints.jsonl#L454) | POST /artifactory/api/checksum/sha256 | Client match |
| [L-4dc8e03a59](api-endpoints.jsonl#L464) | POST /artifactory/api/copy/{srcRepoKey}/{srcFilePath} | Client match |
| [L-18c2ba56f3](api-endpoints.jsonl#L470) | POST /artifactory/api/distribute | No exact client match |
| [L-5dc1dc2081](api-endpoints.jsonl#L494) | POST /artifactory/api/move/{srcRepoKey}/{srcFilePath} | Client match |
| [L-8a3fbb2bfe](api-endpoints.jsonl#L541) | POST /artifactory/api/signed/url | No exact client match |
| [L-e88031cb9e](api-endpoints.jsonl#L542) | POST /artifactory/api/signed/url/key | No exact client match |
| [L-3ec5709558](api-endpoints.jsonl#L543) | POST /artifactory/api/storageinfo/calculate | Client match |
| [L-a55b02c6f6](api-endpoints.jsonl#L559) | POST /artifactory/api/system/storage/optimize | Gated client match |
| [L-66ad5b26b9](api-endpoints.jsonl#L560) | POST /artifactory/api/system/storage/prune/start | Gated client match |
| [L-66b0bfb0f7](api-endpoints.jsonl#L561) | POST /artifactory/api/system/storage/prune/stop | Gated client match |
| [L-b6d29bb1a3](api-endpoints.jsonl#L583) | POST /artifactory/api/zap/{repoPath} | No exact client match |
| [L-e4d1f8d631](api-endpoints.jsonl#L671) | PUT /artifactory/api/storage/{repoKey}/{itemPath} | Client match |
| [L-b3012c0454](api-endpoints.jsonl#L676) | PUT /artifactory/{repoKey}/{archivePath} | Client match |
| [L-11bc6beb93](api-endpoints.jsonl#L677) | PUT /artifactory/{repoKey}/{filePath}/checksum | No exact client match |

### JFrog Artifactory Build API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-163582214a](api-endpoints.jsonl#L39) | DELETE /artifactory/api/build/{buildName} | No exact client match |
| [L-662a6b7aab](api-endpoints.jsonl#L151) | GET /artifactory/api/build | Client match |
| [L-e0b9cc79cb](api-endpoints.jsonl#L152) | GET /artifactory/api/build/{buildName} | Client match |
| [L-1f786d5fe2](api-endpoints.jsonl#L153) | GET /artifactory/api/build/{buildName}/{buildNumber} | Client match |
| [L-5a21fa9676](api-endpoints.jsonl#L448) | POST /artifactory/api/build/append/{buildName}/{buildNumber} | No exact client match |
| [L-b4a2b1ff47](api-endpoints.jsonl#L449) | POST /artifactory/api/build/delete | Client match |
| [L-22b418e6db](api-endpoints.jsonl#L450) | POST /artifactory/api/build/promote/{buildName}/{buildNumber} | Client match |
| [L-6585d5a4fd](api-endpoints.jsonl#L451) | POST /artifactory/api/build/rename/{buildName} | Client match |
| [L-a56941d6ec](api-endpoints.jsonl#L452) | POST /artifactory/api/build/retention/{buildName} | Client match |
| [L-6a046ef944](api-endpoints.jsonl#L472) | POST /artifactory/api/docker/{repoKey}/v2/promote | No exact client match |
| [L-04f867a3b9](api-endpoints.jsonl#L642) | PUT /artifactory/api/build | Client match |

### JFrog Artifactory Cleanup Policies API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-a9a165ed10](api-endpoints.jsonl#L40) | DELETE /artifactory/api/cleanup/builds/policies/{policyKey} | Client match |
| [L-8692a23ff3](api-endpoints.jsonl#L41) | DELETE /artifactory/api/cleanup/bundles/policies/{policyKey} | Client match |
| [L-75e24158ec](api-endpoints.jsonl#L42) | DELETE /artifactory/api/cleanup/packages/policies/{policyKey} | Client match |
| [L-08b7fab69e](api-endpoints.jsonl#L154) | GET /artifactory/api/cleanup/builds/policies | No exact client match |
| [L-7625690c25](api-endpoints.jsonl#L155) | GET /artifactory/api/cleanup/builds/policies/{policyKey} | Client match |
| [L-b2e5158dd4](api-endpoints.jsonl#L156) | GET /artifactory/api/cleanup/bundles/policies | No exact client match |
| [L-ae2a702a0e](api-endpoints.jsonl#L157) | GET /artifactory/api/cleanup/bundles/policies/{policyKey} | Client match |
| [L-27fe94e2cd](api-endpoints.jsonl#L158) | GET /artifactory/api/cleanup/packages/policies | No exact client match |
| [L-99c8625480](api-endpoints.jsonl#L159) | GET /artifactory/api/cleanup/packages/policies/{policyKey} | Client match |
| [L-b17bf96cec](api-endpoints.jsonl#L160) | GET /artifactory/api/cleanup/policies/runs/downloadReport | Client match |
| [L-77f93f3f8e](api-endpoints.jsonl#L161) | GET /artifactory/api/cleanup/policies/runs/summaryReports | Client match |
| [L-d7f625d524](api-endpoints.jsonl#L162) | GET /artifactory/api/cleanup/policies/runs/view | Client match |
| [L-27da2c61cb](api-endpoints.jsonl#L163) | GET /artifactory/api/cleanup/policies/runs/{policyKey}/{triggerId} | No exact client match |
| [L-f12e7ef35e](api-endpoints.jsonl#L164) | GET /artifactory/api/cleanup/policies/view | Client match |
| [L-f2f762cc2f](api-endpoints.jsonl#L455) | POST /artifactory/api/cleanup/builds/policies/{policyKey} | Client match |
| [L-fcf2d894eb](api-endpoints.jsonl#L456) | POST /artifactory/api/cleanup/builds/policies/{policyKey}/enablement | Client match |
| [L-617c5a44ee](api-endpoints.jsonl#L457) | POST /artifactory/api/cleanup/bundles/policies/{policyKey} | Client match |
| [L-18f092237a](api-endpoints.jsonl#L458) | POST /artifactory/api/cleanup/bundles/policies/{policyKey}/enablement | Client match |
| [L-43f67e71d2](api-endpoints.jsonl#L459) | POST /artifactory/api/cleanup/packages/policies/{policyKey} | Client match |
| [L-2c50f49daf](api-endpoints.jsonl#L460) | POST /artifactory/api/cleanup/packages/policies/{policyKey}/enablement | Client match |
| [L-9c2225d3c2](api-endpoints.jsonl#L643) | PUT /artifactory/api/cleanup/builds/policies/{policyKey} | Client match |
| [L-4431e75b32](api-endpoints.jsonl#L644) | PUT /artifactory/api/cleanup/builds/policies/{policyKey}/run | Client match |
| [L-e61d000729](api-endpoints.jsonl#L645) | PUT /artifactory/api/cleanup/bundles/policies/{policyKey} | Client match |
| [L-811e86034d](api-endpoints.jsonl#L646) | PUT /artifactory/api/cleanup/bundles/policies/{policyKey}/run | Client match |
| [L-599bfb5e58](api-endpoints.jsonl#L647) | PUT /artifactory/api/cleanup/packages/policies/{policyKey} | Client match |
| [L-fc367e1f07](api-endpoints.jsonl#L648) | PUT /artifactory/api/cleanup/packages/policies/{policyKey}/run | Client match |
| [L-4bfe5c21bf](api-endpoints.jsonl#L649) | PUT /artifactory/api/cleanup/policies/forceDisableAll | No exact client match |
| [L-abea2fa933](api-endpoints.jsonl#L650) | PUT /artifactory/api/cleanup/policies/runs/forceStopAll | No exact client match |
| [L-63415f88a4](api-endpoints.jsonl#L651) | PUT /artifactory/api/cleanup/policies/runs/{runId} | Client match |

### JFrog Artifactory Cold Storage API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-484747a737](api-endpoints.jsonl#L49) | DELETE /artifactory/api/retention/archive/policies/{policyKey} | No exact client match |
| [L-e749c76ea3](api-endpoints.jsonl#L213) | GET /artifactory/api/retention/archive/executions | No exact client match |
| [L-c925f28d9a](api-endpoints.jsonl#L214) | GET /artifactory/api/retention/archive/policies | No exact client match |
| [L-c87ea11443](api-endpoints.jsonl#L215) | GET /artifactory/api/retention/archive/policies/{policyKey} | No exact client match |
| [L-2122e3d001](api-endpoints.jsonl#L216) | GET /artifactory/api/retention/namespace | No exact client match |
| [L-c413f0a970](api-endpoints.jsonl#L217) | GET /artifactory/api/retention/restore/executions | No exact client match |
| [L-8e582c1664](api-endpoints.jsonl#L513) | POST /artifactory/api/retention/archive/policies/convertToAql | No exact client match |
| [L-f918d29ba3](api-endpoints.jsonl#L514) | POST /artifactory/api/retention/archive/policies/preview | No exact client match |
| [L-6a7b93669f](api-endpoints.jsonl#L515) | POST /artifactory/api/retention/archive/policies/{policyKey} | No exact client match |
| [L-95752d8cf7](api-endpoints.jsonl#L516) | POST /artifactory/api/retention/archive/policies/{policyKey}/preview | No exact client match |
| [L-c64d83c671](api-endpoints.jsonl#L517) | POST /artifactory/api/retention/archive/policies/{policyKey}/stop | No exact client match |
| [L-92a14655a9](api-endpoints.jsonl#L518) | POST /artifactory/api/retention/archive/policies/{policyKey}/trigger | No exact client match |
| [L-f9e2bb9296](api-endpoints.jsonl#L521) | POST /artifactory/api/retention/restore | No exact client match |
| [L-0db145fca8](api-endpoints.jsonl#L522) | POST /artifactory/api/retention/search | No exact client match |
| [L-970b7736d8](api-endpoints.jsonl#L523) | POST /artifactory/api/retention/searchPackages | No exact client match |
| [L-8ca65b8f75](api-endpoints.jsonl#L663) | PUT /artifactory/api/retention/archive/policies/{policyKey} | No exact client match |

### JFrog Artifactory Evidence API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-1baadb1827](api-endpoints.jsonl#L70) | DELETE /evidence/api/v1/entity/{type}/{id}/{evidenceName} | No exact client match |
| [L-3aa2490bd6](api-endpoints.jsonl#L71) | DELETE /evidence/api/v1/evidence/{selector} | Client match |
| [L-b04029eca8](api-endpoints.jsonl#L321) | GET /evidence/api/v1/entity/{type}/{id} | Gated client match |
| [L-21e2c943c5](api-endpoints.jsonl#L322) | GET /evidence/api/v1/evidence-by-id/{id} | Client match |
| [L-0edc69fc43](api-endpoints.jsonl#L323) | GET /evidence/api/v1/evidence-search | Client match |
| [L-04e1d9bb2d](api-endpoints.jsonl#L324) | GET /evidence/api/v1/subject/{subjectRepoPath} | No exact client match |
| [L-c53ea74a8f](api-endpoints.jsonl#L586) | POST /evidence/api/v1/entity/{type}/{id} | No exact client match |
| [L-36d8839967](api-endpoints.jsonl#L587) | POST /evidence/api/v1/evidence/prepare | No exact client match |
| [L-1fd1de6cd7](api-endpoints.jsonl#L588) | POST /evidence/api/v1/subject/{subjectRepoPath} | No exact client match |

### JFrog Artifactory Federated Repositories API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-f06cad2ac6](api-endpoints.jsonl#L44) | DELETE /artifactory/api/federation/binaries/failures/delete | Gated client match |
| [L-f149b75f49](api-endpoints.jsonl#L62) | DELETE /artifactory/api/v1/service_trust/pairing/{usecase} | No exact client match |
| [L-30723f60b1](api-endpoints.jsonl#L172) | GET /artifactory/api/federation/binaries/failures/list | Client match |
| [L-a361e837e7](api-endpoints.jsonl#L173) | GET /artifactory/api/federation/inconsistentRepos | No exact client match |
| [L-5c7031e6ea](api-endpoints.jsonl#L176) | GET /artifactory/api/federation/state | Client match |
| [L-a7bccff8fa](api-endpoints.jsonl#L177) | GET /artifactory/api/federation/status/connectionStates/{repoKey} | Client match |
| [L-37f51c1952](api-endpoints.jsonl#L178) | GET /artifactory/api/federation/status/mirrorsLag | Client match |
| [L-b7d7b156ba](api-endpoints.jsonl#L179) | GET /artifactory/api/federation/status/repo/{repoKey} | Client match |
| [L-8372133c62](api-endpoints.jsonl#L180) | GET /artifactory/api/federation/status/stateList | Client match |
| [L-b5eb4a22eb](api-endpoints.jsonl#L181) | GET /artifactory/api/federation/status/stateSummary | Client match |
| [L-8250609509](api-endpoints.jsonl#L182) | GET /artifactory/api/federation/status/unavailableMirrors | Client match |
| [L-e15c14221a](api-endpoints.jsonl#L279) | GET /artifactory/api/v2/federation/status/repo/{repoKey} | Client match |
| [L-25b63dc1d7](api-endpoints.jsonl#L474) | POST /artifactory/api/federation/configSync/{repoKey} | Client match |
| [L-b1f779fc18](api-endpoints.jsonl#L475) | POST /artifactory/api/federation/convertToLocal | Client match |
| [L-52512a0de6](api-endpoints.jsonl#L476) | POST /artifactory/api/federation/forceFullSync/{repoKey} | Client match |
| [L-1245093d75](api-endpoints.jsonl#L477) | POST /artifactory/api/federation/fullSync/{repoKey} | No exact client match |
| [L-67335433be](api-endpoints.jsonl#L478) | POST /artifactory/api/federation/migrate/{repoKey} | Client match |
| [L-a3010d33db](api-endpoints.jsonl#L479) | POST /artifactory/api/federation/reconnect | Client match |
| [L-8f4a380f7e](api-endpoints.jsonl#L480) | POST /artifactory/api/federation/recovery | No exact client match |
| [L-05b6865219](api-endpoints.jsonl#L481) | POST /artifactory/api/federation/removeMember | Gated client match |
| [L-b48a009faf](api-endpoints.jsonl#L575) | POST /artifactory/api/v1/service_trust/pairing/{usecase} | No exact client match |
| [L-68e1530d8c](api-endpoints.jsonl#L653) | PUT /artifactory/api/federation/binaries/failures/replay | Gated client match |
| [L-b8749bd695](api-endpoints.jsonl#L654) | PUT /artifactory/api/federation/prioritization/{repoKey} | Client match |
| [L-b0e7029574](api-endpoints.jsonl#L655) | PUT /artifactory/api/federation/propagateCreatedTime | No exact client match |
| [L-0a330cc902](api-endpoints.jsonl#L673) | PUT /artifactory/api/v1/service_trust/pairing/{usecase} | No exact client match |

### JFrog Artifactory Import & Export API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-7b597f6c14](api-endpoints.jsonl#L171) | GET /artifactory/api/export/system | No exact client match |
| [L-053f3a76aa](api-endpoints.jsonl#L185) | GET /artifactory/api/import/system | No exact client match |
| [L-e74416efab](api-endpoints.jsonl#L446) | POST /artifactory/api/artifactexport/repository | Gated client match |
| [L-fa62430af0](api-endpoints.jsonl#L473) | POST /artifactory/api/export/system | Gated client match |
| [L-513358d59b](api-endpoints.jsonl#L488) | POST /artifactory/api/import/repositories | Client match |
| [L-65e70b7aef](api-endpoints.jsonl#L489) | POST /artifactory/api/import/system | Gated client match |

### JFrog Artifactory Live Logs API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-e0e066a13f](api-endpoints.jsonl#L259) | GET /artifactory/api/system/logs/config | Gated client match |
| [L-abee918736](api-endpoints.jsonl#L260) | GET /artifactory/api/system/logs/data | Gated client match |

### JFrog Artifactory Loggers API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-6e588fd600](api-endpoints.jsonl#L57) | DELETE /artifactory/api/system/debug/loggers | No exact client match |
| [L-6f2495591f](api-endpoints.jsonl#L254) | GET /artifactory/api/system/debug/loggers/{className} | No exact client match |
| [L-9eec030e64](api-endpoints.jsonl#L547) | POST /artifactory/api/system/debug/loggers | No exact client match |

### JFrog Artifactory Package Reroute Config API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-00dbe99a96](api-endpoints.jsonl#L45) | DELETE /artifactory/api/package-reroute/config/{type} | No exact client match |
| [L-7a984918be](api-endpoints.jsonl#L189) | GET /artifactory/api/package-reroute/config | No exact client match |
| [L-e0c15f0cd6](api-endpoints.jsonl#L190) | GET /artifactory/api/package-reroute/config/{type} | No exact client match |
| [L-44cca87d5a](api-endpoints.jsonl#L659) | PUT /artifactory/api/package-reroute/config/{type} | No exact client match |

### JFrog Artifactory Package Type Specific APIs

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-7da897ea27](api-endpoints.jsonl#L166) | GET /artifactory/api/cran/{repoKey}/move-archives | No exact client match |
| [L-0227ebb136](api-endpoints.jsonl#L195) | GET /artifactory/api/puppet/{repoKey}/v3/modules | No exact client match |
| [L-88de37d259](api-endpoints.jsonl#L196) | GET /artifactory/api/puppet/{repoKey}/v3/modules/{userModule} | No exact client match |
| [L-68582f4e33](api-endpoints.jsonl#L197) | GET /artifactory/api/puppet/{repoKey}/v3/releases | No exact client match |
| [L-bd33ffe0e7](api-endpoints.jsonl#L198) | GET /artifactory/api/puppet/{repoKey}/v3/releases/{userModuleVersion} | No exact client match |
| [L-19c298b183](api-endpoints.jsonl#L199) | GET /artifactory/api/pypi/{repository}/pypi/{package}/json | No exact client match |
| [L-4d74984b17](api-endpoints.jsonl#L200) | GET /artifactory/api/pypi/{repository}/pypi/{package}/{version}/json | Client match |
| [L-a85ecd64fa](api-endpoints.jsonl#L290) | GET /artifactory/api/vcs/branches/{repoKey}/{userOrg}/{repo} | No exact client match |
| [L-34c58d16be](api-endpoints.jsonl#L291) | GET /artifactory/api/vcs/downloadBranch/{repoKey}/{userOrg}/{branchName} | No exact client match |
| [L-df3fafe3b6](api-endpoints.jsonl#L292) | GET /artifactory/api/vcs/downloadBranch/{repoKey}/{userOrg}/{repo}/archive/refs/{branchName} | No exact client match |
| [L-e8f948ce0e](api-endpoints.jsonl#L293) | GET /artifactory/api/vcs/downloadBranch/{repoKey}/{userOrg}/{repo}/{branchName} | No exact client match |
| [L-9f7b08681c](api-endpoints.jsonl#L294) | GET /artifactory/api/vcs/downloadBranchFile/{repoKey}/{userOrg}/{branchName} | No exact client match |
| [L-8bb2a92df7](api-endpoints.jsonl#L295) | GET /artifactory/api/vcs/downloadBranchFile/{repoKey}/{userOrg}/{repo}/archive/refs/{branchName} | No exact client match |
| [L-ff3a29eaa6](api-endpoints.jsonl#L296) | GET /artifactory/api/vcs/downloadBranchFile/{repoKey}/{userOrg}/{repo}/{branchName} | No exact client match |
| [L-79f19e4807](api-endpoints.jsonl#L297) | GET /artifactory/api/vcs/downloadCommit/{repoKey}/{userOrg}/{repo}/{commitId} | No exact client match |
| [L-4630e932f7](api-endpoints.jsonl#L298) | GET /artifactory/api/vcs/downloadRelease/{repoKey}/{userOrg}/{repo}/{releaseName} | No exact client match |
| [L-eef8c7a61f](api-endpoints.jsonl#L299) | GET /artifactory/api/vcs/downloadTag/{repoKey}/{userOrg}/{tagName} | No exact client match |
| [L-51ff8d0c61](api-endpoints.jsonl#L300) | GET /artifactory/api/vcs/downloadTag/{repoKey}/{userOrg}/{repo}/archive/refs/{tagName} | No exact client match |
| [L-6853cc218a](api-endpoints.jsonl#L301) | GET /artifactory/api/vcs/downloadTag/{repoKey}/{userOrg}/{repo}/{tagName} | No exact client match |
| [L-0017aec2d1](api-endpoints.jsonl#L302) | GET /artifactory/api/vcs/downloadTagFile/{repoKey}/{userOrg}/{tagName} | No exact client match |
| [L-2b02f0c80e](api-endpoints.jsonl#L303) | GET /artifactory/api/vcs/downloadTagFile/{repoKey}/{userOrg}/{repo}/archive/refs/{tagName} | No exact client match |
| [L-d6fc085d63](api-endpoints.jsonl#L304) | GET /artifactory/api/vcs/downloadTagFile/{repoKey}/{userOrg}/{repo}/{tagName} | No exact client match |
| [L-1d185f2263](api-endpoints.jsonl#L305) | GET /artifactory/api/vcs/refs/{repoKey}/{userOrg}/{repo} | No exact client match |
| [L-3e72b5f4bb](api-endpoints.jsonl#L306) | GET /artifactory/api/vcs/tags/{repoKey}/{userOrg}/{repo} | No exact client match |
| [L-8ff6462622](api-endpoints.jsonl#L440) | POST /artifactory/api/alpine/{repoKey}/reindex | No exact client match |
| [L-7bc32376e6](api-endpoints.jsonl#L447) | POST /artifactory/api/bower/{repoKey}/reindex | No exact client match |
| [L-592bc14858](api-endpoints.jsonl#L453) | POST /artifactory/api/cargo/{repoKey}/reindex | Client match |
| [L-b301d7b9a3](api-endpoints.jsonl#L461) | POST /artifactory/api/cocoapods/{repoKey}/reindex | No exact client match |
| [L-621ff6b3d6](api-endpoints.jsonl#L462) | POST /artifactory/api/conan/{repoKey}/reindex | Client match |
| [L-fb0d17bdc0](api-endpoints.jsonl#L463) | POST /artifactory/api/conda/{repoKey}/reindex | Client match |
| [L-2fe95a1048](api-endpoints.jsonl#L465) | POST /artifactory/api/cran/reindex/{repoKey} | Client match |
| [L-ce728538eb](api-endpoints.jsonl#L466) | POST /artifactory/api/deb/indexCached/{repoKey} | No exact client match |
| [L-ae85b39521](api-endpoints.jsonl#L467) | POST /artifactory/api/deb/reindex/{repoKey} | Client match |
| [L-f0556ec88b](api-endpoints.jsonl#L468) | POST /artifactory/api/deb/{repoKey}/snapshot | No exact client match |
| [L-481f8e4665](api-endpoints.jsonl#L484) | POST /artifactory/api/gems/{repoKey}/reindex | Client match |
| [L-d97d7e8cc0](api-endpoints.jsonl#L486) | POST /artifactory/api/helm/{repoKey}/reindex | Client match |
| [L-e8b0e7f1ca](api-endpoints.jsonl#L487) | POST /artifactory/api/helm/{repoKey}/{pathForPartialReindex}/reindex | No exact client match |
| [L-4c9ae3b41e](api-endpoints.jsonl#L490) | POST /artifactory/api/maven | Client match |
| [L-94e95ba5cc](api-endpoints.jsonl#L491) | POST /artifactory/api/maven/calculateMetadata/{repoKey}/{folderPath} | No exact client match |
| [L-03db95a6e2](api-endpoints.jsonl#L492) | POST /artifactory/api/maven/generatePom/{repoKey}/{jarFilePath} | Client match |
| [L-d2e6f585ff](api-endpoints.jsonl#L495) | POST /artifactory/api/npm/{repoKey}/reindex | Client match |
| [L-bcc3eb4103](api-endpoints.jsonl#L496) | POST /artifactory/api/nuget/{repoKey}/reindex | Client match |
| [L-a88a2b167c](api-endpoints.jsonl#L497) | POST /artifactory/api/opkg/reindex/{repoKey} | No exact client match |
| [L-66f556531f](api-endpoints.jsonl#L501) | POST /artifactory/api/pub/{repoKey}/reindex | No exact client match |
| [L-22235cce53](api-endpoints.jsonl#L502) | POST /artifactory/api/pypi/{repoKey}/reindex | Client match |
| [L-4c86da03ed](api-endpoints.jsonl#L544) | POST /artifactory/api/swift/{repoKey}/reindex | No exact client match |
| [L-ac869b4282](api-endpoints.jsonl#L564) | POST /artifactory/api/terraform/{repoKey}/reindex | Client match |
| [L-5b4668afef](api-endpoints.jsonl#L582) | POST /artifactory/api/yum/{repoKey} | No exact client match |

### JFrog Artifactory Plugins API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-50800255b4](api-endpoints.jsonl#L191) | GET /artifactory/api/plugins | No exact client match |
| [L-8f9a785122](api-endpoints.jsonl#L192) | GET /artifactory/api/plugins/build/staging/{strategyName} | No exact client match |
| [L-fd03d2c282](api-endpoints.jsonl#L193) | GET /artifactory/api/plugins/download/{pluginName} | No exact client match |
| [L-a97ee1608d](api-endpoints.jsonl#L194) | GET /artifactory/api/plugins/{pluginType} | No exact client match |
| [L-7cf238e1f0](api-endpoints.jsonl#L498) | POST /artifactory/api/plugins/build/promote/{promotionName}/{buildName}/{buildNumber} | No exact client match |
| [L-c579e5d1f4](api-endpoints.jsonl#L499) | POST /artifactory/api/plugins/execute/{executionName} | No exact client match |
| [L-4c9b1d4b0f](api-endpoints.jsonl#L500) | POST /artifactory/api/plugins/reload | No exact client match |

### JFrog Artifactory Release Bundles V1 API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-add9eeaa57](api-endpoints.jsonl#L46) | DELETE /artifactory/api/release/bundles/source/{bundleName}/{bundleVersion} | No exact client match |
| [L-ddeded28b1](api-endpoints.jsonl#L201) | GET /artifactory/api/release/bundles | No exact client match |
| [L-ea19130f02](api-endpoints.jsonl#L202) | GET /artifactory/api/release/bundles/{bundleName} | No exact client match |
| [L-b870af0297](api-endpoints.jsonl#L203) | GET /artifactory/api/release/bundles/{bundleName}/{bundleVersion} | No exact client match |
| [L-9baae81c7e](api-endpoints.jsonl#L204) | GET /artifactory/api/release/import/{name}/{version}/status | No exact client match |
| [L-1776298faf](api-endpoints.jsonl#L503) | POST /artifactory/api/release/import | No exact client match |

### JFrog Artifactory Repositories API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-2a8f550ccb](api-endpoints.jsonl#L48) | DELETE /artifactory/api/repositories/{repoKey} | Client match |
| [L-645d39dcb8](api-endpoints.jsonl#L63) | DELETE /artifactory/api/v2/repositories/batch | Client match |
| [L-fae9325843](api-endpoints.jsonl#L143) | GET /artifactory/api/admin/projects/{projectKey}/connectableRepos | Client match |
| [L-d41dd80daa](api-endpoints.jsonl#L144) | GET /artifactory/api/admin/repositories/{repoKey}/projectScopedConsumers | Gated client match |
| [L-dbc9e350dc](api-endpoints.jsonl#L208) | GET /artifactory/api/repositories | Client match |
| [L-78d013006a](api-endpoints.jsonl#L209) | GET /artifactory/api/repositories/configurations | Client match |
| [L-8f24333758](api-endpoints.jsonl#L210) | GET /artifactory/api/repositories/existence | Client match |
| [L-b1eb2f9b78](api-endpoints.jsonl#L211) | GET /artifactory/api/repositories/{repoKey} | Client match |
| [L-af4dd09792](api-endpoints.jsonl#L212) | GET /artifactory/api/repositories/{remoteRepoName}/configuration | No exact client match |
| [L-b6c5d2170b](api-endpoints.jsonl#L280) | GET /artifactory/api/v2/repositories/batch | No exact client match |
| [L-08456be247](api-endpoints.jsonl#L281) | GET /artifactory/api/v2/repositories/{repoKey} | No exact client match |
| [L-f15dc7fb29](api-endpoints.jsonl#L512) | POST /artifactory/api/repositories/{repoKey} | Client match |
| [L-fe78891bea](api-endpoints.jsonl#L576) | POST /artifactory/api/v2/repositories/batch | No exact client match |
| [L-282798155d](api-endpoints.jsonl#L662) | PUT /artifactory/api/repositories/{repoKey} | Client match |
| [L-321a3f89fb](api-endpoints.jsonl#L674) | PUT /artifactory/api/v2/repositories/batch | No exact client match |

### JFrog Artifactory Repository Replication API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-2653b43280](api-endpoints.jsonl#L47) | DELETE /artifactory/api/replications/{repoKey} | Client match |
| [L-d0a6e0fa8c](api-endpoints.jsonl#L165) | GET /artifactory/api/config/storage/checksumReplication | No exact client match |
| [L-6494bda458](api-endpoints.jsonl#L205) | GET /artifactory/api/replication/{repoPath} | Client match |
| [L-90650ef501](api-endpoints.jsonl#L206) | GET /artifactory/api/replications/channels/{repoKey} | No exact client match |
| [L-4dcf308969](api-endpoints.jsonl#L207) | GET /artifactory/api/replications/{repoKey} | Client match |
| [L-44fb4ca785](api-endpoints.jsonl#L262) | GET /artifactory/api/system/replications | Client match |
| [L-dc4b925684](api-endpoints.jsonl#L504) | POST /artifactory/api/replication/execute/{repoPath} | Client match |
| [L-1940893f23](api-endpoints.jsonl#L506) | POST /artifactory/api/replications/channels/establishChannel | No exact client match |
| [L-d4fb4a2fda](api-endpoints.jsonl#L507) | POST /artifactory/api/replications/channels/release | No exact client match |
| [L-b6c6ff5e2f](api-endpoints.jsonl#L508) | POST /artifactory/api/replications/channels/removeChannel | No exact client match |
| [L-ddf0285df8](api-endpoints.jsonl#L509) | POST /artifactory/api/replications/multiple/{repoKey} | Client match |
| [L-4918d8f53a](api-endpoints.jsonl#L510) | POST /artifactory/api/replications/propagateEvents | No exact client match |
| [L-e09a7e4f8c](api-endpoints.jsonl#L511) | POST /artifactory/api/replications/{action} | Client match |
| [L-4af4fae003](api-endpoints.jsonl#L554) | POST /artifactory/api/system/replications/block | Gated client match |
| [L-b73f53ed3d](api-endpoints.jsonl#L555) | POST /artifactory/api/system/replications/unblock | No exact client match |
| [L-699c7d3153](api-endpoints.jsonl#L652) | PUT /artifactory/api/config/storage/checksumReplication | No exact client match |
| [L-09c049bae2](api-endpoints.jsonl#L660) | PUT /artifactory/api/replications/multiple/{repoKey} | No exact client match |
| [L-b69a9b253b](api-endpoints.jsonl#L661) | PUT /artifactory/api/replications/{repoKey} | Client match |

### JFrog Artifactory Retention (Release Bundle v1) API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c2f378aade](api-endpoints.jsonl#L272) | GET /artifactory/api/v1/bundle/retention/audit | No exact client match |
| [L-66476a5374](api-endpoints.jsonl#L273) | GET /artifactory/api/v1/bundle/retention/config | No exact client match |
| [L-801b5fb575](api-endpoints.jsonl#L274) | GET /artifactory/api/v1/bundle/retention/config/enable | No exact client match |
| [L-2543cef948](api-endpoints.jsonl#L567) | POST /artifactory/api/v1/bundle/retention/config | No exact client match |
| [L-b23e21afe8](api-endpoints.jsonl#L568) | POST /artifactory/api/v1/bundle/retention/config/enable | No exact client match |
| [L-22b7d32325](api-endpoints.jsonl#L569) | POST /artifactory/api/v1/bundle/retention/delete | No exact client match |
| [L-d90fb96e5e](api-endpoints.jsonl#L570) | POST /artifactory/api/v1/bundle/retention/keep | No exact client match |
| [L-0f76f03eab](api-endpoints.jsonl#L571) | POST /artifactory/api/v1/bundle/retention/report | No exact client match |

### JFrog Artifactory Searches API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-40bae5e8a7](api-endpoints.jsonl#L167) | GET /artifactory/api/docker/{repo-key}/v2/_catalog | No exact client match |
| [L-c164b84b44](api-endpoints.jsonl#L168) | GET /artifactory/api/docker/{repo-key}/v2/{imageName}/tags/list | Client match |
| [L-cd4312125e](api-endpoints.jsonl#L218) | GET /artifactory/api/search/archive | Client match |
| [L-a4d85edabc](api-endpoints.jsonl#L219) | GET /artifactory/api/search/artifact | Client match |
| [L-cea43b4f94](api-endpoints.jsonl#L220) | GET /artifactory/api/search/badChecksum | Client match |
| [L-cffeed4208](api-endpoints.jsonl#L221) | GET /artifactory/api/search/checksum | Client match |
| [L-0ef5ceb47d](api-endpoints.jsonl#L222) | GET /artifactory/api/search/creation | Client match |
| [L-c005c64253](api-endpoints.jsonl#L223) | GET /artifactory/api/search/dates | Client match |
| [L-57853c829d](api-endpoints.jsonl#L224) | GET /artifactory/api/search/dependency | Client match |
| [L-e13d0fb5a4](api-endpoints.jsonl#L225) | GET /artifactory/api/search/gavc | Client match |
| [L-ab8e2584f2](api-endpoints.jsonl#L226) | GET /artifactory/api/search/latestVersion | Client match |
| [L-cde27bd537](api-endpoints.jsonl#L227) | GET /artifactory/api/search/license | No exact client match |
| [L-d9084b0296](api-endpoints.jsonl#L228) | GET /artifactory/api/search/pattern | Client match |
| [L-d23c3f526e](api-endpoints.jsonl#L229) | GET /artifactory/api/search/prop | Client match |
| [L-ab1b50a808](api-endpoints.jsonl#L230) | GET /artifactory/api/search/usage | Client match |
| [L-ededf2414f](api-endpoints.jsonl#L231) | GET /artifactory/api/search/versions | Client match |
| [L-6fe784caa7](api-endpoints.jsonl#L307) | GET /artifactory/api/versions/{repo}/{path} | No exact client match |
| [L-7a9db4a003](api-endpoints.jsonl#L471) | POST /artifactory/api/docker/{repo-key}/v2/parentManifests | No exact client match |
| [L-7333c7d2af](api-endpoints.jsonl#L524) | POST /artifactory/api/search/aql | Client match |
| [L-dd17e5e187](api-endpoints.jsonl#L525) | POST /artifactory/api/search/buildArtifacts | Client match |

### JFrog Artifactory Security API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-f5f0809c6f](api-endpoints.jsonl#L50) | DELETE /artifactory/api/security/apiKey | No exact client match |
| [L-09d9627f1e](api-endpoints.jsonl#L51) | DELETE /artifactory/api/security/apiKey/{username} | No exact client match |
| [L-8eda8c8292](api-endpoints.jsonl#L53) | DELETE /artifactory/api/security/keypair/{keyPairName} | Client match |
| [L-b49bc16535](api-endpoints.jsonl#L59) | DELETE /artifactory/api/system/security/certificates/{certificateAlias} | Client match |
| [L-cfe91fea01](api-endpoints.jsonl#L64) | DELETE /artifactory/api/v2/repositories/{repoName}/keyPairs/primary | No exact client match |
| [L-3738f373ba](api-endpoints.jsonl#L65) | DELETE /artifactory/api/v2/repositories/{repoName}/keyPairs/secondary | No exact client match |
| [L-5da8dde9e6](api-endpoints.jsonl#L66) | DELETE /artifactory/api/v2/repositories/{repoName}/keyPairs/{keyName} | No exact client match |
| [L-684465f494](api-endpoints.jsonl#L67) | DELETE /artifactory/api/v2/security/permissions/{permissionTargetName} | No exact client match |
| [L-0f44db3dc5](api-endpoints.jsonl#L184) | GET /artifactory/api/gpg/key/public | Gated client match |
| [L-a8c15cff20](api-endpoints.jsonl#L232) | GET /artifactory/api/security/apiKey | No exact client match |
| [L-23e918b1f4](api-endpoints.jsonl#L233) | GET /artifactory/api/security/configuration/passwordExpirationPolicy | Client match |
| [L-ac64675ef3](api-endpoints.jsonl#L234) | GET /artifactory/api/security/encryptedPassword | No exact client match |
| [L-9e1d99fb7a](api-endpoints.jsonl#L237) | GET /artifactory/api/security/keypair | Client match |
| [L-b992ccfebf](api-endpoints.jsonl#L238) | GET /artifactory/api/security/keypair/public/repositories/{repoKey} | No exact client match |
| [L-6ad1d4dd43](api-endpoints.jsonl#L239) | GET /artifactory/api/security/keypair/{keyPairName} | No exact client match |
| [L-575b01913c](api-endpoints.jsonl#L240) | GET /artifactory/api/security/lockedUsers | Client match |
| [L-4b613d1135](api-endpoints.jsonl#L242) | GET /artifactory/api/security/permissions/{permissionTargetName} | No exact client match |
| [L-dda2b3199f](api-endpoints.jsonl#L244) | GET /artifactory/api/security/userLockPolicy | Client match |
| [L-e0e3c0a834](api-endpoints.jsonl#L246) | GET /artifactory/api/security/users/{userName} | No exact client match |
| [L-9f4c3d5545](api-endpoints.jsonl#L264) | GET /artifactory/api/system/security/certificates | Client match |
| [L-8b4d898268](api-endpoints.jsonl#L265) | GET /artifactory/api/system/service_id | No exact client match |
| [L-52d726d72f](api-endpoints.jsonl#L282) | GET /artifactory/api/v2/repositories/{repoName}/keyPairs/primary/public | No exact client match |
| [L-956e8fb2b6](api-endpoints.jsonl#L283) | GET /artifactory/api/v2/repositories/{repoName}/keyPairs/secondary/public | No exact client match |
| [L-f1f881cd9d](api-endpoints.jsonl#L284) | GET /artifactory/api/v2/security/permissions | Client match |
| [L-38cd5c05c5](api-endpoints.jsonl#L285) | GET /artifactory/api/v2/security/permissions/groups/{groupName} | Client match |
| [L-aeca8b6444](api-endpoints.jsonl#L286) | GET /artifactory/api/v2/security/permissions/users/{userName} | Client match |
| [L-1efe932b9e](api-endpoints.jsonl#L287) | GET /artifactory/api/v2/security/permissions/{permissionTargetName} | No exact client match |
| [L-a80d8078f1](api-endpoints.jsonl#L385) | HEAD /artifactory/api/v2/security/permissions/{permissionTargetName} | No exact client match |
| [L-6eed3b445c](api-endpoints.jsonl#L526) | POST /artifactory/api/security/apiKey | No exact client match |
| [L-c9ec700421](api-endpoints.jsonl#L528) | POST /artifactory/api/security/keypair | Client match |
| [L-cb8287777a](api-endpoints.jsonl#L529) | POST /artifactory/api/security/keypair/verify | Gated client match |
| [L-ce570fb7bf](api-endpoints.jsonl#L530) | POST /artifactory/api/security/keys/trusted | Gated client match |
| [L-d12319604b](api-endpoints.jsonl#L532) | POST /artifactory/api/security/unlockAllUsers | Gated client match |
| [L-dc14249e55](api-endpoints.jsonl#L533) | POST /artifactory/api/security/unlockUsers | No exact client match |
| [L-19355e4b9e](api-endpoints.jsonl#L536) | POST /artifactory/api/security/users/authorization/expirePassword | No exact client match |
| [L-688f22e30a](api-endpoints.jsonl#L539) | POST /artifactory/api/security/users/authorization/unexpirePassword/{userName} | No exact client match |
| [L-ed52e6c93e](api-endpoints.jsonl#L548) | POST /artifactory/api/system/decrypt | No exact client match |
| [L-b4d315e85f](api-endpoints.jsonl#L549) | POST /artifactory/api/system/encrypt | No exact client match |
| [L-4dabfacee0](api-endpoints.jsonl#L557) | POST /artifactory/api/system/security/certificates/{certificateAlias} | Client match |
| [L-8af97dd5ec](api-endpoints.jsonl#L577) | POST /artifactory/api/v2/repositories/{repoName}/keyPairs | Gated client match |
| [L-06118f7009](api-endpoints.jsonl#L578) | POST /artifactory/api/v2/repositories/{repoName}/keyPairs/primary | No exact client match |
| [L-f02b3794f6](api-endpoints.jsonl#L579) | POST /artifactory/api/v2/repositories/{repoName}/keyPairs/promote | No exact client match |
| [L-20df9365de](api-endpoints.jsonl#L580) | POST /artifactory/api/v2/repositories/{repoName}/keyPairs/secondary | No exact client match |
| [L-e1b332ddbc](api-endpoints.jsonl#L581) | POST /artifactory/api/v2/security/permissions/{permissionTargetName} | No exact client match |
| [L-836db5f395](api-endpoints.jsonl#L656) | PUT /artifactory/api/gpg/key/private | Gated client match |
| [L-bc7cd4b1e0](api-endpoints.jsonl#L657) | PUT /artifactory/api/gpg/key/public | Gated client match |
| [L-4f8a471f7c](api-endpoints.jsonl#L658) | PUT /artifactory/api/gpg/passphrase | Gated client match |
| [L-10264a0fd6](api-endpoints.jsonl#L664) | PUT /artifactory/api/security/apiKey | No exact client match |
| [L-0f92c8c8df](api-endpoints.jsonl#L667) | PUT /artifactory/api/security/keypair | No exact client match |
| [L-f90d971eb7](api-endpoints.jsonl#L668) | PUT /artifactory/api/security/permissions/{permissionTargetName} | No exact client match |
| [L-830593c8a1](api-endpoints.jsonl#L669) | PUT /artifactory/api/security/userLockPolicy | No exact client match |
| [L-b7f0c49182](api-endpoints.jsonl#L675) | PUT /artifactory/api/v2/security/permissions/{permissionTargetName} | No exact client match |

### JFrog Artifactory Smart Archiving API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-fc171e5605](api-endpoints.jsonl#L38) | DELETE /artifactory/api/archive/v2/packages/policies/{policyKey} | No exact client match |
| [L-7fb37f66dc](api-endpoints.jsonl#L146) | GET /artifactory/api/archive/v2/packages/policies | No exact client match |
| [L-680afa4695](api-endpoints.jsonl#L147) | GET /artifactory/api/archive/v2/packages/policies/runs/downloadReport | No exact client match |
| [L-f209cb9b32](api-endpoints.jsonl#L148) | GET /artifactory/api/archive/v2/packages/policies/runs/summaryReports | No exact client match |
| [L-b814bdffc7](api-endpoints.jsonl#L149) | GET /artifactory/api/archive/v2/packages/policies/view | No exact client match |
| [L-f57b2a30f6](api-endpoints.jsonl#L150) | GET /artifactory/api/archive/v2/packages/policies/{policyKey} | No exact client match |
| [L-68eb519f41](api-endpoints.jsonl#L442) | POST /artifactory/api/archive/v2/packages/policies/{policyKey} | No exact client match |
| [L-c71e19bd43](api-endpoints.jsonl#L443) | POST /artifactory/api/archive/v2/packages/policies/{policyKey}/enablement | No exact client match |
| [L-f52578a4bb](api-endpoints.jsonl#L444) | POST /artifactory/api/archive/v2/restore/packages | No exact client match |
| [L-95f9d62201](api-endpoints.jsonl#L637) | PUT /artifactory/api/archive/v2/packages/policies/forceDisableAll | No exact client match |
| [L-5465190797](api-endpoints.jsonl#L638) | PUT /artifactory/api/archive/v2/packages/policies/runs/forceStopAll | No exact client match |
| [L-bf8c93198b](api-endpoints.jsonl#L639) | PUT /artifactory/api/archive/v2/packages/policies/runs/{runId} | No exact client match |
| [L-f67704fded](api-endpoints.jsonl#L640) | PUT /artifactory/api/archive/v2/packages/policies/{policyKey} | No exact client match |
| [L-d01058c2eb](api-endpoints.jsonl#L641) | PUT /artifactory/api/archive/v2/packages/policies/{policyKey}/run | No exact client match |

### JFrog Artifactory Trash Can/Garbage Collection API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-ce7a7d5c5e](api-endpoints.jsonl#L61) | DELETE /artifactory/api/trash/clean/{repoPath} | Client match |
| [L-459dbd8f8b](api-endpoints.jsonl#L469) | POST /artifactory/api/deleteDirectoryTrashProperty/start | No exact client match |
| [L-361bf69f17](api-endpoints.jsonl#L558) | POST /artifactory/api/system/storage/gc | Client match |
| [L-ec80a7f172](api-endpoints.jsonl#L565) | POST /artifactory/api/trash/empty | Gated client match |
| [L-3f410b91df](api-endpoints.jsonl#L566) | POST /artifactory/api/trash/restore/{fromPath} | Client match |

### LDAP API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-dbeed14c14](api-endpoints.jsonl#L11) | DELETE /access/api/v1/ldap/groups/{name} | No exact client match |
| [L-cd51c84233](api-endpoints.jsonl#L12) | DELETE /access/api/v1/ldap/settings/{key} | No exact client match |
| [L-bad12a4061](api-endpoints.jsonl#L86) | GET /access/api/v1/ldap/groups | No exact client match |
| [L-6fdad6818d](api-endpoints.jsonl#L87) | GET /access/api/v1/ldap/groups/strategy | No exact client match |
| [L-356587b0fe](api-endpoints.jsonl#L88) | GET /access/api/v1/ldap/groups/{name} | No exact client match |
| [L-63175d91f4](api-endpoints.jsonl#L89) | GET /access/api/v1/ldap/settings | No exact client match |
| [L-67ab8d043b](api-endpoints.jsonl#L90) | GET /access/api/v1/ldap/settings/{key} | No exact client match |
| [L-067e7daed3](api-endpoints.jsonl#L404) | POST /access/api/v1/ldap/groups | No exact client match |
| [L-90102298d2](api-endpoints.jsonl#L405) | POST /access/api/v1/ldap/groups/import | No exact client match |
| [L-5b20081acb](api-endpoints.jsonl#L406) | POST /access/api/v1/ldap/groups/search | No exact client match |
| [L-8407e8edf3](api-endpoints.jsonl#L407) | POST /access/api/v1/ldap/groups/{name}/refresh | No exact client match |
| [L-adbb9f5532](api-endpoints.jsonl#L408) | POST /access/api/v1/ldap/settings | No exact client match |
| [L-7796fb1ee2](api-endpoints.jsonl#L409) | POST /access/api/v1/ldap/settings/test | No exact client match |
| [L-82483e706f](api-endpoints.jsonl#L614) | PUT /access/api/v1/ldap/groups | No exact client match |
| [L-72e7f2c7c6](api-endpoints.jsonl#L615) | PUT /access/api/v1/ldap/settings | No exact client match |

### OIDC API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-ffc7653f56](api-endpoints.jsonl#L13) | DELETE /access/api/v1/oidc/{name} | No exact client match |
| [L-66151e9d03](api-endpoints.jsonl#L14) | DELETE /access/api/v1/oidc/{provider_name}/identity_mappings/{mapping_name} | No exact client match |
| [L-01da615781](api-endpoints.jsonl#L92) | GET /access/api/v1/oidc | No exact client match |
| [L-69c656e051](api-endpoints.jsonl#L93) | GET /access/api/v1/oidc/{name} | No exact client match |
| [L-2b770d3586](api-endpoints.jsonl#L94) | GET /access/api/v1/oidc/{provider_name}/identity_mappings | No exact client match |
| [L-4beb9a26c3](api-endpoints.jsonl#L95) | GET /access/api/v1/oidc/{provider_name}/identity_mappings/{mapping_name} | No exact client match |
| [L-50a8d824ee](api-endpoints.jsonl#L411) | POST /access/api/v1/oidc | No exact client match |
| [L-41a891392b](api-endpoints.jsonl#L412) | POST /access/api/v1/oidc/token | No exact client match |
| [L-347fae73db](api-endpoints.jsonl#L413) | POST /access/api/v1/oidc/{provider_name}/identity_mappings | No exact client match |
| [L-9291ac396e](api-endpoints.jsonl#L616) | PUT /access/api/v1/oidc/{name} | No exact client match |
| [L-920ca69db5](api-endpoints.jsonl#L617) | PUT /access/api/v1/oidc/{provider_name}/identity_mappings/{mapping_name} | No exact client match |

### OneModel API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-0178a8a219](api-endpoints.jsonl#L352) | GET /onemodel/api/v1/cosmo/metrics | No exact client match |
| [L-929a1eac53](api-endpoints.jsonl#L353) | GET /onemodel/api/v1/metrics | No exact client match |
| [L-c36f11ea79](api-endpoints.jsonl#L354) | GET /onemodel/api/v1/supergraph/schema | No exact client match |
| [L-9b27c6e3f6](api-endpoints.jsonl#L355) | GET /onemodel/api/v1/system/liveness | No exact client match |
| [L-3f5f9fe493](api-endpoints.jsonl#L356) | GET /onemodel/api/v1/system/ping | No exact client match |
| [L-3c9315e5da](api-endpoints.jsonl#L357) | GET /onemodel/api/v1/system/readiness | No exact client match |
| [L-65ddbc248c](api-endpoints.jsonl#L598) | POST /onemodel/api/v1/graphql | Client match |

### Permissions API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-c623017287](api-endpoints.jsonl#L32) | DELETE /access/api/v2/permissions/{permissionName} | Client match |
| [L-08effe4fd8](api-endpoints.jsonl#L33) | DELETE /access/api/v2/permissions/{permissionName}/{resourceType} | Client match |
| [L-e2610e6c17](api-endpoints.jsonl#L129) | GET /access/api/v2/permissions | Client match |
| [L-17de5fc78b](api-endpoints.jsonl#L130) | GET /access/api/v2/permissions/{permissionName} | Client match |
| [L-9aca2a81db](api-endpoints.jsonl#L131) | GET /access/api/v2/permissions/{permissionName}/{resourceType} | No exact client match |
| [L-384604e54d](api-endpoints.jsonl#L393) | PATCH /access/api/v2/permissions/{permissionName}/{resourceType} | No exact client match |
| [L-4ac095477f](api-endpoints.jsonl#L430) | POST /access/api/v2/permissions | Client match |
| [L-31e9296bcc](api-endpoints.jsonl#L633) | PUT /access/api/v2/permissions/{permissionName}/{resourceType} | Client match |

### platform

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-38a1941a63](api-endpoints.jsonl#L91) | Access metrics | No exact client match · Returns OpenMetrics text for the Access service. |
| [L-acfd93041a](api-endpoints.jsonl#L187) | OAuth callback | No exact client match · Redirect/callback URL registered at the provider; receives the authorization code after the user approves. |
| [L-df7573f944](api-endpoints.jsonl#L317) | Event service metrics | No exact client match · Returns OpenMetrics text for the Event (webhook trigger) service. |
| [L-cb661e6718](api-endpoints.jsonl#L325) | JFConnect metrics | No exact client match · Returns OpenMetrics text for the JFConnect service. |
| [L-3a1983aa38](api-endpoints.jsonl#L351) | Observability metrics | No exact client match · Returns OpenMetrics text for the Observability service. |
| [L-5f9e794ebf](api-endpoints.jsonl#L358) | Router metrics | No exact client match · Returns OpenMetrics text for the Router (Traefik-based) service. |
| [L-7839fc9c6b](api-endpoints.jsonl#L366) | Topology metrics | No exact client match · Returns OpenMetrics text for the Topology service. |
| [L-369aeba146](api-endpoints.jsonl#L383) | Workers metrics | No exact client match · Returns OpenMetrics text for worker executions. |
| [L-2d910cb84b](api-endpoints.jsonl#L401) | AWS IAM token exchange | No exact client match · Accepts SigV4 STS GetCallerIdentity headers (Authorization, X-Amz-Date, X-Amz-Security-Token, X-Amz-Region-Set) plus expires_in/description and returns a JFrog access token for the mapped user. |
| [L-4dd7567aa2](api-endpoints.jsonl#L574) | regenerate cold pairing token for namespace | No exact client match · Re-issues a pairing token for an existing cold namespace to re-establish trust after token revocation. |
| [L-168ddd4e5d](api-endpoints.jsonl#L600) | SAML assertion consumer service | No exact client match · Receives the IdP's HTTP-POST SAML response, verifies its signature and logs the user in. |

### Projects API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-91b455a052](api-endpoints.jsonl#L15) | DELETE /access/api/v1/projects/_/attach/repositories/{repoName} | Client match |
| [L-92889af6b4](api-endpoints.jsonl#L16) | DELETE /access/api/v1/projects/_/share/repositories/{repoName} | No exact client match |
| [L-b3c1ee52f7](api-endpoints.jsonl#L17) | DELETE /access/api/v1/projects/_/share/repositories/{repoName}/{targetProjectKey} | Client match |
| [L-20fd0a70f8](api-endpoints.jsonl#L18) | DELETE /access/api/v1/projects/{projectKey} | Client match |
| [L-030b638785](api-endpoints.jsonl#L20) | DELETE /access/api/v1/projects/{projectKey}/groups/{group} | Client match |
| [L-94b91aa3ca](api-endpoints.jsonl#L21) | DELETE /access/api/v1/projects/{projectKey}/roles/{role} | Client match |
| [L-6fa6b354f2](api-endpoints.jsonl#L22) | DELETE /access/api/v1/projects/{projectKey}/users/{user} | Client match |
| [L-23de6f7565](api-endpoints.jsonl#L96) | GET /access/api/v1/projects | Client match |
| [L-f3ec798056](api-endpoints.jsonl#L97) | GET /access/api/v1/projects/_/repositories/{repoName} | Client match |
| [L-367ec28521](api-endpoints.jsonl#L98) | GET /access/api/v1/projects/{projectKey} | Client match |
| [L-b08dee4c16](api-endpoints.jsonl#L100) | GET /access/api/v1/projects/{projectKey}/groups | Client match |
| [L-ba41b87846](api-endpoints.jsonl#L101) | GET /access/api/v1/projects/{projectKey}/groups/{group} | No exact client match |
| [L-055d07e6e8](api-endpoints.jsonl#L102) | GET /access/api/v1/projects/{projectKey}/roles | Client match |
| [L-6ddb094bb2](api-endpoints.jsonl#L103) | GET /access/api/v1/projects/{projectKey}/roles/{role} | Client match |
| [L-81182ee5b7](api-endpoints.jsonl#L104) | GET /access/api/v1/projects/{projectKey}/users | Client match |
| [L-9aac34c394](api-endpoints.jsonl#L105) | GET /access/api/v1/projects/{projectKey}/users/{user} | No exact client match |
| [L-77121e096c](api-endpoints.jsonl#L132) | GET /access/api/v2/projects | No exact client match |
| [L-21aa57bd5a](api-endpoints.jsonl#L414) | POST /access/api/v1/projects | Client match |
| [L-a41be46d2a](api-endpoints.jsonl#L417) | POST /access/api/v1/projects/{projectKey}/roles | Client match |
| [L-9e6d2a70de](api-endpoints.jsonl#L618) | PUT /access/api/v1/projects/_/attach/repositories/{repoName}/{targetProjectKey} | Client match |
| [L-f09ecbba67](api-endpoints.jsonl#L619) | PUT /access/api/v1/projects/_/share/repositories/{repoName} | No exact client match |
| [L-b3634c371c](api-endpoints.jsonl#L620) | PUT /access/api/v1/projects/_/share/repositories/{repoName}/{targetProjectKey} | Client match |
| [L-04ef899ce5](api-endpoints.jsonl#L621) | PUT /access/api/v1/projects/{projectKey} | Client match |
| [L-8175efb936](api-endpoints.jsonl#L622) | PUT /access/api/v1/projects/{projectKey}/groups/{group} | Client match |
| [L-4fc0eff091](api-endpoints.jsonl#L623) | PUT /access/api/v1/projects/{projectKey}/roles/{role} | Client match |
| [L-97d444b1d8](api-endpoints.jsonl#L624) | PUT /access/api/v1/projects/{projectKey}/users/{user} | Client match |

### Release Lifecycle Management API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-800511bdcc](api-endpoints.jsonl#L72) | DELETE /lifecycle/api/v2/release_bundle/export/{name}/{version} | Gated client match |
| [L-d335df9d61](api-endpoints.jsonl#L73) | DELETE /lifecycle/api/v2/release_bundle/received/{release_bundle_name}/{release_bundle_version} | No exact client match |
| [L-e3dd03d81f](api-endpoints.jsonl#L74) | DELETE /lifecycle/api/v2/release_bundle/records/{name}/{version} | Client match |
| [L-4a4a3f9c43](api-endpoints.jsonl#L75) | DELETE /lifecycle/api/v2/release_bundle/records/{name}/{version}/tag | Client match |
| [L-68dab16221](api-endpoints.jsonl#L331) | GET /lifecycle/api/v2/promotion/records/{name} | No exact client match |
| [L-8be41dac00](api-endpoints.jsonl#L332) | GET /lifecycle/api/v2/promotion/records/{name}/{version} | Client match |
| [L-90d4c078d3](api-endpoints.jsonl#L333) | GET /lifecycle/api/v2/promotion/records/{name}/{version}/{created} | No exact client match |
| [L-cad42b6eb5](api-endpoints.jsonl#L334) | GET /lifecycle/api/v2/promotion/release-bundles-by-environment/{environment} | Client match |
| [L-aef76ec8c6](api-endpoints.jsonl#L335) | GET /lifecycle/api/v2/promotion/statuses/{name}/{version}/{created} | Client match |
| [L-0c4be559ff](api-endpoints.jsonl#L336) | GET /lifecycle/api/v2/promotion/{repositoryPath} | No exact client match |
| [L-5f9f05f5c2](api-endpoints.jsonl#L337) | GET /lifecycle/api/v2/release_bundle/export/{name}/{version}/status | Gated client match |
| [L-ffe83ae6bd](api-endpoints.jsonl#L338) | GET /lifecycle/api/v2/release_bundle/groups | Client match |
| [L-a9bcda2de1](api-endpoints.jsonl#L339) | GET /lifecycle/api/v2/release_bundle/names | Client match |
| [L-ad58d4a289](api-endpoints.jsonl#L340) | GET /lifecycle/api/v2/release_bundle/received | Client match |
| [L-67d5aaa4a6](api-endpoints.jsonl#L341) | GET /lifecycle/api/v2/release_bundle/received/{release_bundle_name} | No exact client match |
| [L-bf245b0c29](api-endpoints.jsonl#L342) | GET /lifecycle/api/v2/release_bundle/received/{release_bundle_name}/{release_bundle_version}/artifacts | Client match |
| [L-16ac0c17c5](api-endpoints.jsonl#L343) | GET /lifecycle/api/v2/release_bundle/received/{release_bundle_name}/{release_bundle_version}/status | No exact client match |
| [L-e9e42c3a2f](api-endpoints.jsonl#L344) | GET /lifecycle/api/v2/release_bundle/records/deleted | No exact client match |
| [L-bf0ddcb16e](api-endpoints.jsonl#L345) | GET /lifecycle/api/v2/release_bundle/records/{name} | Client match |
| [L-9d44a0a272](api-endpoints.jsonl#L346) | GET /lifecycle/api/v2/release_bundle/records/{name}/latest | Client match |
| [L-e633dfe62d](api-endpoints.jsonl#L347) | GET /lifecycle/api/v2/release_bundle/records/{name}/{version} | Client match |
| [L-5c0909713d](api-endpoints.jsonl#L348) | GET /lifecycle/api/v2/release_bundle/search-by-artifact | No exact client match |
| [L-cee6830030](api-endpoints.jsonl#L349) | GET /lifecycle/api/v2/release_bundle/signatures/{name}/{version} | Client match |
| [L-13aa33a4b5](api-endpoints.jsonl#L350) | GET /lifecycle/api/v2/release_bundle/statuses/{name}/{version} | Client match |
| [L-124d0bc37c](api-endpoints.jsonl#L399) | PATCH /lifecycle/api/v2/release_bundle | Client match |
| [L-409e181bdc](api-endpoints.jsonl#L590) | POST /lifecycle/api/v2/promotion/records/{name}/{version} | Client match |
| [L-2ea5ea77f7](api-endpoints.jsonl#L591) | POST /lifecycle/api/v2/promotion/rollback/{name}/{version} | Client match |
| [L-9ff45c9064](api-endpoints.jsonl#L592) | POST /lifecycle/api/v2/release_bundle | Client match |
| [L-c552d869b6](api-endpoints.jsonl#L593) | POST /lifecycle/api/v2/release_bundle/export/{name}/{version} | Gated client match |
| [L-bdb2928042](api-endpoints.jsonl#L594) | POST /lifecycle/api/v2/release_bundle/import | Gated client match |
| [L-2ecd08392f](api-endpoints.jsonl#L595) | POST /lifecycle/api/v2/release_bundle/records/{name}/{version}/restore | No exact client match |
| [L-fe4151381b](api-endpoints.jsonl#L596) | POST /lifecycle/api/v2/release_bundle/{name}/{version}/finalize | No exact client match |
| [L-0308152627](api-endpoints.jsonl#L680) | PUT /lifecycle/api/v2/release_bundle/records/{name}/{version}/tag | Client match |

### SAML API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-318696f140](api-endpoints.jsonl#L24) | DELETE /access/api/v1/saml/{name} | No exact client match |
| [L-37884d38ce](api-endpoints.jsonl#L108) | GET /access/api/v1/saml | No exact client match |
| [L-85202979c9](api-endpoints.jsonl#L109) | GET /access/api/v1/saml/general_settings | No exact client match |
| [L-b2fe111644](api-endpoints.jsonl#L110) | GET /access/api/v1/saml/{name} | No exact client match |
| [L-40155ff12b](api-endpoints.jsonl#L419) | POST /access/api/v1/saml | No exact client match |
| [L-ca276b1797](api-endpoints.jsonl#L626) | PUT /access/api/v1/saml/general_settings | No exact client match |
| [L-184b1f4fde](api-endpoints.jsonl#L627) | PUT /access/api/v1/saml/{name} | No exact client match |

### SCIM API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-ab9cf642ea](api-endpoints.jsonl#L25) | DELETE /access/api/v1/scim/v2/Groups/{groupName} | No exact client match |
| [L-fc8c5d2d7d](api-endpoints.jsonl#L26) | DELETE /access/api/v1/scim/v2/Users/{username} | No exact client match |
| [L-eb855ab15d](api-endpoints.jsonl#L111) | GET /access/api/v1/scim/v2/Groups | No exact client match |
| [L-e8e0e312da](api-endpoints.jsonl#L112) | GET /access/api/v1/scim/v2/Groups/{groupName} | No exact client match |
| [L-37d5776857](api-endpoints.jsonl#L113) | GET /access/api/v1/scim/v2/ResourceTypes | No exact client match |
| [L-a5d0482e45](api-endpoints.jsonl#L114) | GET /access/api/v1/scim/v2/Schemas | No exact client match |
| [L-cc7e262a71](api-endpoints.jsonl#L115) | GET /access/api/v1/scim/v2/Schemas/{schemaId} | No exact client match |
| [L-6b43815f55](api-endpoints.jsonl#L116) | GET /access/api/v1/scim/v2/ServiceProviderConfig | No exact client match |
| [L-1b7194b767](api-endpoints.jsonl#L117) | GET /access/api/v1/scim/v2/Users | No exact client match |
| [L-609afa1a32](api-endpoints.jsonl#L118) | GET /access/api/v1/scim/v2/Users/{username} | No exact client match |
| [L-6505602d35](api-endpoints.jsonl#L387) | PATCH /access/api/v1/scim/v2/Groups/{groupName} | No exact client match |
| [L-981f571118](api-endpoints.jsonl#L388) | PATCH /access/api/v1/scim/v2/Users/{username} | No exact client match |
| [L-99088a762f](api-endpoints.jsonl#L420) | POST /access/api/v1/scim/v2/Groups | No exact client match |
| [L-a97a18b2fa](api-endpoints.jsonl#L421) | POST /access/api/v1/scim/v2/Users | No exact client match |
| [L-996471da40](api-endpoints.jsonl#L628) | PUT /access/api/v1/scim/v2/Groups/{groupName} | No exact client match |
| [L-bbac28861a](api-endpoints.jsonl#L629) | PUT /access/api/v1/scim/v2/Users/{username} | No exact client match |

### security

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-9435ed4325](api-endpoints.jsonl#L36) | Delete custom license | No exact client match · Admin deletes a custom license; rejected if it is assigned to packages. |
| [L-d765a3b879](api-endpoints.jsonl#L37) | remove license from component | No exact client match · Removes a named license from a component identified by component_id query parameter. |
| [L-f940693710](api-endpoints.jsonl#L141) | List custom licenses | No exact client match · Returns all Catalog custom licenses. |
| [L-8bbf1f87d5](api-endpoints.jsonl#L142) | Get custom license | No exact client match · Returns a single custom license by name. |
| [L-7f5778c46c](api-endpoints.jsonl#L188) | Package reroute redirect entry point | No exact client match · Given a percent-encoded url query of the original public registry URL, returns 302/307 with a Location pointing at the mapped Artifactory remote repository path. |
| [L-9b28bea80c](api-endpoints.jsonl#L315) | Catalog service ping | No exact client match · Standalone Catalog answers 200 on its ping path; 404 indicates legacy embedded catalog. |
| [L-31701e8490](api-endpoints.jsonl#L384) | Package reroute redirect target (HEAD) | No exact client match · HEAD requests redirected by the SASE edge are also resolved by the package reroute endpoint. |
| [L-8c69c34117](api-endpoints.jsonl#L437) | Create custom license | No exact client match · Admin creates a custom license with name, license_text and category. |
| [L-246762a611](api-endpoints.jsonl#L438) | add license to component | No exact client match · Assigns a named license to one component version given package_id and version. |
| [L-66977bdc58](api-endpoints.jsonl#L439) | add license to multiple components | No exact client match · Assigns one license to a list of component versions in one request. |
| [L-5bc96866b5](api-endpoints.jsonl#L601) | set component copyrights | No exact client match · Replaces the list of copyright strings for a component id. |
| [L-3758c9fe86](api-endpoints.jsonl#L636) | Update custom license | No exact client match · Admin updates an existing custom license. |

### Stages & Lifecycles

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-59c3256314](api-endpoints.jsonl#L34) | DELETE /access/api/v2/stages/{stageName} | Client match |
| [L-96767f0b98](api-endpoints.jsonl#L128) | GET /access/api/v2/lifecycle | Client match |
| [L-372afa19da](api-endpoints.jsonl#L133) | GET /access/api/v2/stages | Client match |
| [L-a28dfcc4c0](api-endpoints.jsonl#L134) | GET /access/api/v2/stages/{stageName} | Client match |
| [L-4c4b1f877d](api-endpoints.jsonl#L392) | PATCH /access/api/v2/lifecycle | Client match |
| [L-b4801c25d0](api-endpoints.jsonl#L394) | PATCH /access/api/v2/stages/{stageName} | Client match |
| [L-c1d0620d0d](api-endpoints.jsonl#L431) | POST /access/api/v2/stages | Client match |

### System & Configuration API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-dcad1cec4c](api-endpoints.jsonl#L30) | DELETE /access/api/v1/vault/configs/{vault_key} | No exact client match |
| [L-9c0e133f0a](api-endpoints.jsonl#L78) | GET /access/api/v1/cert/ca | No exact client match |
| [L-a01daceac8](api-endpoints.jsonl#L79) | GET /access/api/v1/cert/root | No exact client match |
| [L-30afa53fed](api-endpoints.jsonl#L80) | GET /access/api/v1/config/security/authentication/basic_authentication_enabled | Client match |
| [L-9f1a6f33b4](api-endpoints.jsonl#L81) | GET /access/api/v1/config/security/user_lock_policy | Client match |
| [L-d8fe6ea58f](api-endpoints.jsonl#L121) | GET /access/api/v1/system/ping | No exact client match |
| [L-bd4dfd6b0d](api-endpoints.jsonl#L124) | GET /access/api/v1/vault/configs | No exact client match |
| [L-768a0456a1](api-endpoints.jsonl#L386) | PATCH /access/api/v1/config/security/password_policy | Gated client match |
| [L-09d26e2147](api-endpoints.jsonl#L410) | POST /access/api/v1/logshipping/config | No exact client match |
| [L-b6f09682df](api-endpoints.jsonl#L423) | POST /access/api/v1/system/backup/export | No exact client match |
| [L-781b4a6001](api-endpoints.jsonl#L424) | POST /access/api/v1/system/backup/import | No exact client match |
| [L-02f8ee296a](api-endpoints.jsonl#L428) | POST /access/api/v1/vault/configs/test | No exact client match |
| [L-7bf096e072](api-endpoints.jsonl#L608) | PUT /access/api/v1/config/security/authentication/basic_authentication_enabled | No exact client match |
| [L-abf59fe785](api-endpoints.jsonl#L609) | PUT /access/api/v1/config/security/password_policy | No exact client match |
| [L-abfe3946ae](api-endpoints.jsonl#L610) | PUT /access/api/v1/config/security/user_lock_policy | No exact client match |
| [L-964ff5205c](api-endpoints.jsonl#L631) | PUT /access/api/v1/vault/configs/{vault_key} | No exact client match |

### Users API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-a5ca69df3a](api-endpoints.jsonl#L35) | DELETE /access/api/v2/users/{username} | Client match |
| [L-13362dde8b](api-endpoints.jsonl#L135) | GET /access/api/v2/users | Client match |
| [L-e64937f4fb](api-endpoints.jsonl#L136) | GET /access/api/v2/users/{username} | Client match |
| [L-8e1a5971dc](api-endpoints.jsonl#L395) | PATCH /access/api/v2/users/{username} | Client match |
| [L-6e38e53d54](api-endpoints.jsonl#L396) | PATCH /access/api/v2/users/{username}/groups | Client match |
| [L-031d08445a](api-endpoints.jsonl#L432) | POST /access/api/v2/users | Client match |
| [L-e5a0b8910c](api-endpoints.jsonl#L433) | POST /access/api/v2/users/expire_password_for_all_users | Gated client match |
| [L-8755b127ac](api-endpoints.jsonl#L434) | POST /access/api/v2/users/unexpire_password_for_all_users | Gated client match |
| [L-914dfc077e](api-endpoints.jsonl#L435) | POST /access/api/v2/users/{username}/password/expire | Client match |
| [L-ee709aafdc](api-endpoints.jsonl#L436) | POST /access/api/v2/users/{username}/unlock | Client match |
| [L-c6f5b5c407](api-endpoints.jsonl#L635) | PUT /access/api/v2/users/{username}/password | Client match |

### Webhooks API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-cf717c65d7](api-endpoints.jsonl#L69) | DELETE /event/api/v1/subscriptions/{key} | Client match |
| [L-80b7e364a6](api-endpoints.jsonl#L318) | GET /event/api/v1/subscriptions | Client match |
| [L-5f0d9f29ad](api-endpoints.jsonl#L319) | GET /event/api/v1/subscriptions/{key} | Client match |
| [L-ef3609140e](api-endpoints.jsonl#L320) | GET /event/api/v1/troubleshooting | Gated client match |
| [L-34be6f5097](api-endpoints.jsonl#L584) | POST /event/api/v1/subscriptions | Client match |
| [L-41c66d0d34](api-endpoints.jsonl#L585) | POST /event/api/v1/subscriptions/test | Client match |
| [L-215995743f](api-endpoints.jsonl#L678) | PUT /event/api/v1/subscriptions/{key} | Client match |

### Workers API

| ID | Capability | Expected behaviour |
|---|---|---|
| [L-bd5c33e67e](api-endpoints.jsonl#L76) | DELETE /worker/api/v1/workers/{workerKey} | No exact client match |
| [L-f0cf59a55a](api-endpoints.jsonl#L375) | GET /worker/api/v1/actions | No exact client match |
| [L-06e320c71e](api-endpoints.jsonl#L376) | GET /worker/api/v1/execution_history | No exact client match |
| [L-c6a205e78a](api-endpoints.jsonl#L377) | GET /worker/api/v1/scaffold/tsconfig | No exact client match |
| [L-12fa78bdc8](api-endpoints.jsonl#L378) | GET /worker/api/v1/system/liveness | No exact client match |
| [L-da9a9a734c](api-endpoints.jsonl#L379) | GET /worker/api/v1/system/readiness | No exact client match |
| [L-cc9a91bea0](api-endpoints.jsonl#L380) | GET /worker/api/v1/workers | No exact client match |
| [L-44632c119d](api-endpoints.jsonl#L381) | GET /worker/api/v1/workers/{workerKey} | No exact client match |
| [L-eee8f522c5](api-endpoints.jsonl#L382) | GET /worker/api/v2/actions | No exact client match |
| [L-622d6b99ba](api-endpoints.jsonl#L602) | POST /worker/api/v1/execute/{workerKey} | No exact client match |
| [L-79536d18d3](api-endpoints.jsonl#L603) | POST /worker/api/v1/rerun/{workerKey} | No exact client match |
| [L-fb8da8d5ec](api-endpoints.jsonl#L604) | POST /worker/api/v1/test | No exact client match |
| [L-64242028fe](api-endpoints.jsonl#L605) | POST /worker/api/v1/test/{workerKey} | No exact client match |
| [L-bc0254bc92](api-endpoints.jsonl#L606) | POST /worker/api/v1/workers | No exact client match |
| [L-a7c33694dc](api-endpoints.jsonl#L682) | PUT /worker/api/v1/workers | No exact client match |

## Client calls verified against route declarations only (50)

- `DELETE /api/v1/admin/sso/oidc/:p`
- `DELETE /api/v1/security/findings/:p/acknowledge`
- `DELETE /artifactory/:p/:p`
- `DELETE /xray/api/v1/ignore_rules/:p`
- `DELETE /xray/api/v1/reports/:p`
- `DELETE /xray/api/v2/policies/:p`
- `DELETE /xray/api/v2/watches/:p`
- `GET /api/v1/admin/sso/oidc`
- `GET /api/v1/containers`
- `GET /api/v1/containers/evidence`
- `GET /api/v1/containers/manifest`
- `GET /api/v1/curation/packages`
- `GET /api/v1/jobs`
- `GET /api/v1/jobs/:p`
- `GET /api/v1/me`
- `GET /api/v1/sbom`
- `GET /api/v1/sbom/:p`
- `GET /api/v1/search/quick`
- `GET /api/v1/security/scans`
- `GET /api/v1/security/scans/:p/findings`
- `GET /api/v1/supply-chain`
- `GET /api/v1/supply-chain/:p/:p`
- `GET /xray/api/v1/ignore_rules`
- `GET /xray/api/v1/reports/export/:p`
- `GET /xray/api/v2/policies`
- `GET /xray/api/v2/watches`
- `PATCH /api/v1/admin/sso/oidc/:p/toggle`
- `POST /api/v1/admin/sso/oidc`
- `POST /api/v1/admin/sso/oidc/:p/groups`
- `POST /api/v1/containers`
- `POST /api/v1/curation/packages/:p/approve`
- `POST /api/v1/curation/packages/:p/block`
- `POST /api/v1/jobs`
- `POST /api/v1/models/snapshots/:p/evidence`
- `POST /api/v1/sbom`
- `POST /api/v1/security/findings/:p/acknowledge`
- `POST /api/v1/security/scan`
- `POST /xray/api/v1/ignore_rules`
- `POST /xray/api/v1/reports`
- `POST /xray/api/v1/reports/abort/:p`
- `POST /xray/api/v1/reports/licenses`
- `POST /xray/api/v1/reports/operationalRisks`
- `POST /xray/api/v1/reports/violations`
- `POST /xray/api/v1/reports/vulnerabilities`
- `POST /xray/api/v1/violations`
- `POST /xray/api/v2/policies`
- `POST /xray/api/v2/watches`
- `PUT /api/v1/admin/sso/oidc/:p`
- `PUT /xray/api/v2/policies/:p`
- `PUT /xray/api/v2/watches/:p`

## Behaviour references (462)

- [REQ-CLI-001](behaviour/cli.md#L95)
- [REQ-CLI-002](behaviour/cli.md#L99)
- [REQ-CLI-003](behaviour/cli.md#L105)
- [REQ-CLI-004](behaviour/cli.md#L115)
- [REQ-CLI-005](behaviour/cli.md#L121)
- [REQ-CLI-006](behaviour/cli.md#L125)
- [REQ-CLI-007](behaviour/cli.md#L129)
- [REQ-CLI-008](behaviour/cli.md#L135)
- [REQ-CLI-009](behaviour/cli.md#L141)
- [REQ-CLI-010](behaviour/cli.md#L146)
- [REQ-CLI-011](behaviour/cli.md#L153)
- [REQ-CLI-012](behaviour/cli.md#L158)
- [REQ-CLI-013](behaviour/cli.md#L163)
- [REQ-CLI-014](behaviour/cli.md#L170)
- [REQ-CLI-015](behaviour/cli.md#L177)
- [REQ-CLI-016](behaviour/cli.md#L186)
- [REQ-CLI-017](behaviour/cli.md#L191)
- [REQ-CLI-018](behaviour/cli.md#L197)
- [REQ-CLI-019](behaviour/cli.md#L203)
- [REQ-CLI-020](behaviour/cli.md#L211)
- [REQ-CLI-021](behaviour/cli.md#L220)
- [REQ-CLI-022](behaviour/cli.md#L225)
- [REQ-CLI-023](behaviour/cli.md#L233)
- [REQ-CLI-024](behaviour/cli.md#L240)
- [REQ-CLI-025](behaviour/cli.md#L246)
- [REQ-CLI-026](behaviour/cli.md#L253)
- [REQ-CLI-027](behaviour/cli.md#L260)
- [REQ-CLI-028](behaviour/cli.md#L263)
- [REQ-CLI-029](behaviour/cli.md#L266)
- [REQ-CLI-030](behaviour/cli.md#L271)
- [REQ-CLI-031](behaviour/cli.md#L277)
- [REQ-CLI-032](behaviour/cli.md#L283)
- [REQ-CLI-033](behaviour/cli.md#L291)
- [REQ-CLI-034](behaviour/cli.md#L302)
- [REQ-CLI-035](behaviour/cli.md#L307)
- [REQ-CLI-036](behaviour/cli.md#L312)
- [REQ-CLI-037](behaviour/cli.md#L318)
- [REQ-CLI-038](behaviour/cli.md#L326)
- [REQ-CLI-039](behaviour/cli.md#L338)
- [REQ-CLI-040](behaviour/cli.md#L342)
- [REQ-CLI-041](behaviour/cli.md#L349)
- [REQ-CLI-042](behaviour/cli.md#L354)
- [REQ-CLI-043](behaviour/cli.md#L358)
- [REQ-CLI-044](behaviour/cli.md#L363)
- [REQ-CLI-045](behaviour/cli.md#L366)
- [REQ-CLI-046](behaviour/cli.md#L373)
- [REQ-CLI-047](behaviour/cli.md#L377)
- [REQ-CLI-048](behaviour/cli.md#L382)
- [REQ-CLI-049](behaviour/cli.md#L386)
- [REQ-CLI-050](behaviour/cli.md#L390)
- [REQ-CLI-051](behaviour/cli.md#L393)
- [REQ-CLI-052](behaviour/cli.md#L397)
- [REQ-CLI-053](behaviour/cli.md#L400)
- [REQ-CLI-054](behaviour/cli.md#L403)
- [REQ-MAVEN-001](behaviour/maven.md#L56)
- [REQ-MAVEN-002](behaviour/maven.md#L63)
- [REQ-MAVEN-003](behaviour/maven.md#L65)
- [REQ-MAVEN-004](behaviour/maven.md#L73)
- [REQ-MAVEN-005](behaviour/maven.md#L80)
- [REQ-MAVEN-006](behaviour/maven.md#L82)
- [REQ-MAVEN-007](behaviour/maven.md#L84)
- [REQ-MAVEN-008](behaviour/maven.md#L86)
- [REQ-MAVEN-009](behaviour/maven.md#L88)
- [REQ-MAVEN-010](behaviour/maven.md#L92)
- [REQ-MAVEN-011](behaviour/maven.md#L97)
- [REQ-MAVEN-012](behaviour/maven.md#L99)
- [REQ-MAVEN-013](behaviour/maven.md#L101)
- [REQ-MAVEN-014](behaviour/maven.md#L105)
- [REQ-MAVEN-015](behaviour/maven.md#L107)
- [REQ-MAVEN-016](behaviour/maven.md#L109)
- [REQ-MAVEN-017](behaviour/maven.md#L111)
- [REQ-MAVEN-018](behaviour/maven.md#L115)
- [REQ-MAVEN-019](behaviour/maven.md#L117)
- [REQ-MAVEN-020](behaviour/maven.md#L121)
- [REQ-MAVEN-021](behaviour/maven.md#L123)
- [REQ-MAVEN-022](behaviour/maven.md#L125)
- [REQ-MAVEN-023](behaviour/maven.md#L127)
- [REQ-MAVEN-024](behaviour/maven.md#L129)
- [REQ-MAVEN-025](behaviour/maven.md#L133)
- [REQ-MAVEN-026](behaviour/maven.md#L135)
- [REQ-MAVEN-027](behaviour/maven.md#L139)
- [REQ-MAVEN-028](behaviour/maven.md#L146)
- [REQ-MAVEN-029](behaviour/maven.md#L148)
- [REQ-MAVEN-030](behaviour/maven.md#L150)
- [REQ-MAVEN-031](behaviour/maven.md#L154)
- [REQ-MAVEN-032](behaviour/maven.md#L158)
- [REQ-MAVEN-033](behaviour/maven.md#L160)
- [REQ-MAVEN-034](behaviour/maven.md#L162)
- [REQ-MAVEN-035](behaviour/maven.md#L164)
- [REQ-MAVEN-036](behaviour/maven.md#L166)
- [REQ-MAVEN-037](behaviour/maven.md#L168)
- [REQ-MAVEN-038](behaviour/maven.md#L173)
- [REQ-MAVEN-039](behaviour/maven.md#L175)
- [REQ-MAVEN-040](behaviour/maven.md#L177)
- [REQ-MAVEN-041](behaviour/maven.md#L179)
- [REQ-MAVEN-042](behaviour/maven.md#L181)
- [REQ-MAVEN-043](behaviour/maven.md#L183)
- [REQ-NPM-001](behaviour/npm.md#L110)
- [REQ-NPM-002](behaviour/npm.md#L116)
- [REQ-NPM-003](behaviour/npm.md#L121)
- [REQ-NPM-004](behaviour/npm.md#L126)
- [REQ-NPM-005](behaviour/npm.md#L131)
- [REQ-NPM-006](behaviour/npm.md#L138)
- [REQ-NPM-007](behaviour/npm.md#L147)
- [REQ-NPM-008](behaviour/npm.md#L152)
- [REQ-NPM-009](behaviour/npm.md#L156)
- [REQ-NPM-010](behaviour/npm.md#L160)
- [REQ-NPM-011](behaviour/npm.md#L164)
- [REQ-NPM-012](behaviour/npm.md#L170)
- [REQ-NPM-013](behaviour/npm.md#L175)
- [REQ-NPM-014](behaviour/npm.md#L182)
- [REQ-NPM-015](behaviour/npm.md#L196)
- [REQ-NPM-016](behaviour/npm.md#L200)
- [REQ-NPM-017](behaviour/npm.md#L204)
- [REQ-NPM-018](behaviour/npm.md#L207)
- [REQ-NPM-019](behaviour/npm.md#L211)
- [REQ-NPM-020](behaviour/npm.md#L214)
- [REQ-NPM-021](behaviour/npm.md#L219)
- [REQ-NPM-022](behaviour/npm.md#L227)
- [REQ-NPM-023](behaviour/npm.md#L235)
- [REQ-NPM-024](behaviour/npm.md#L244)
- [REQ-NPM-025](behaviour/npm.md#L247)
- [REQ-NPM-026](behaviour/npm.md#L251)
- [REQ-NPM-027](behaviour/npm.md#L255)
- [REQ-NPM-028](behaviour/npm.md#L260)
- [REQ-NPM-029](behaviour/npm.md#L273)
- [REQ-NPM-030](behaviour/npm.md#L277)
- [REQ-NPM-031](behaviour/npm.md#L282)
- [REQ-NPM-032](behaviour/npm.md#L286)
- [REQ-NPM-033](behaviour/npm.md#L294)
- [REQ-NPM-034](behaviour/npm.md#L298)
- [REQ-NPM-035](behaviour/npm.md#L304)
- [REQ-NPM-036](behaviour/npm.md#L311)
- [REQ-NPM-037](behaviour/npm.md#L317)
- [REQ-NPM-038](behaviour/npm.md#L320)
- [REQ-NPM-039](behaviour/npm.md#L324)
- [REQ-NPM-040](behaviour/npm.md#L327)
- [REQ-NPM-041](behaviour/npm.md#L330)
- [REQ-NPM-042](behaviour/npm.md#L332)
- [REQ-NPM-043](behaviour/npm.md#L340)
- [REQ-NPM-044](behaviour/npm.md#L335)
- [REQ-OCI-001](behaviour/oci.md#L99)
- [REQ-OCI-002](behaviour/oci.md#L106)
- [REQ-OCI-003](behaviour/oci.md#L112)
- [REQ-OCI-004](behaviour/oci.md#L118)
- [REQ-OCI-005](behaviour/oci.md#L122)
- [REQ-OCI-006](behaviour/oci.md#L128)
- [REQ-OCI-007](behaviour/oci.md#L132)
- [REQ-OCI-008](behaviour/oci.md#L137)
- [REQ-OCI-009](behaviour/oci.md#L141)
- [REQ-OCI-010](behaviour/oci.md#L148)
- [REQ-OCI-011](behaviour/oci.md#L152)
- [REQ-OCI-012](behaviour/oci.md#L158)
- [REQ-OCI-013](behaviour/oci.md#L164)
- [REQ-OCI-014](behaviour/oci.md#L170)
- [REQ-OCI-015](behaviour/oci.md#L177)
- [REQ-OCI-016](behaviour/oci.md#L181)
- [REQ-OCI-017](behaviour/oci.md#L188)
- [REQ-OCI-018](behaviour/oci.md#L194)
- [REQ-OCI-019](behaviour/oci.md#L198)
- [REQ-OCI-020](behaviour/oci.md#L203)
- [REQ-OCI-021](behaviour/oci.md#L213)
- [REQ-OCI-022](behaviour/oci.md#L217)
- [REQ-OCI-023](behaviour/oci.md#L225)
- [REQ-OCI-024](behaviour/oci.md#L229)
- [REQ-OCI-025](behaviour/oci.md#L235)
- [REQ-OCI-026](behaviour/oci.md#L240)
- [REQ-OCI-027](behaviour/oci.md#L244)
- [REQ-OCI-028](behaviour/oci.md#L252)
- [REQ-OCI-029](behaviour/oci.md#L258)
- [REQ-OCI-030](behaviour/oci.md#L266)
- [REQ-OCI-031](behaviour/oci.md#L270)
- [REQ-OCI-032](behaviour/oci.md#L275)
- [REQ-OCI-033](behaviour/oci.md#L280)
- [REQ-OCI-034](behaviour/oci.md#L286)
- [REQ-OCI-035](behaviour/oci.md#L289)
- [REQ-OCI-036](behaviour/oci.md#L299)
- [REQ-OCI-037](behaviour/oci.md#L305)
- [REQ-OCI-038](behaviour/oci.md#L312)
- [REQ-OCI-039](behaviour/oci.md#L318)
- [REQ-OCI-040](behaviour/oci.md#L326)
- [REQ-OCI-041](behaviour/oci.md#L330)
- [REQ-OCI-042](behaviour/oci.md#L336)
- [REQ-OCI-043](behaviour/oci.md#L344)
- [REQ-OCI-044](behaviour/oci.md#L349)
- [REQ-OCI-045](behaviour/oci.md#L353)
- [REQ-OCI-046](behaviour/oci.md#L360)
- [REQ-OCI-047](behaviour/oci.md#L363)
- [REQ-OCI-048](behaviour/oci.md#L365)
- [REQ-OCI-049](behaviour/oci.md#L368)
- [REQ-OCI-050](behaviour/oci.md#L370)
- [REQ-OCI-051](behaviour/oci.md#L373)
- [REQ-OCI-052](behaviour/oci.md#L375)
- [REQ-OCI-053](behaviour/oci.md#L377)
- [REQ-OCI-054](behaviour/oci.md#L378)
- [REQ-OCI-055](behaviour/oci.md#L380)
- [REQ-OCI-056](behaviour/oci.md#L382)
- [REQ-OCI-057](behaviour/oci.md#L384)
- [REQ-PROXY-001](behaviour/proxy.md#L110)
- [REQ-PROXY-002](behaviour/proxy.md#L131)
- [REQ-PROXY-003](behaviour/proxy.md#L136)
- [REQ-PROXY-004](behaviour/proxy.md#L141)
- [REQ-PROXY-005](behaviour/proxy.md#L147)
- [REQ-PROXY-006](behaviour/proxy.md#L153)
- [REQ-PROXY-007](behaviour/proxy.md#L159)
- [REQ-PROXY-008](behaviour/proxy.md#L167)
- [REQ-PROXY-009](behaviour/proxy.md#L172)
- [REQ-PROXY-010](behaviour/proxy.md#L175)
- [REQ-PROXY-011](behaviour/proxy.md#L178)
- [REQ-PROXY-012](behaviour/proxy.md#L183)
- [REQ-PROXY-013](behaviour/proxy.md#L187)
- [REQ-PROXY-014](behaviour/proxy.md#L193)
- [REQ-PROXY-015](behaviour/proxy.md#L199)
- [REQ-PROXY-016](behaviour/proxy.md#L203)
- [REQ-PROXY-017](behaviour/proxy.md#L213)
- [REQ-PROXY-018](behaviour/proxy.md#L218)
- [REQ-PROXY-019](behaviour/proxy.md#L224)
- [REQ-PROXY-020](behaviour/proxy.md#L229)
- [REQ-PROXY-021](behaviour/proxy.md#L235)
- [REQ-PROXY-022](behaviour/proxy.md#L241)
- [REQ-PROXY-023](behaviour/proxy.md#L248)
- [REQ-PROXY-024](behaviour/proxy.md#L260)
- [REQ-PROXY-025](behaviour/proxy.md#L264)
- [REQ-PROXY-026](behaviour/proxy.md#L269)
- [REQ-PROXY-027](behaviour/proxy.md#L276)
- [REQ-PROXY-028](behaviour/proxy.md#L282)
- [REQ-PROXY-029](behaviour/proxy.md#L286)
- [REQ-PROXY-030](behaviour/proxy.md#L291)
- [REQ-PROXY-031](behaviour/proxy.md#L296)
- [REQ-PROXY-032](behaviour/proxy.md#L301)
- [REQ-PROXY-033](behaviour/proxy.md#L306)
- [REQ-PROXY-034](behaviour/proxy.md#L312)
- [REQ-PROXY-035](behaviour/proxy.md#L319)
- [REQ-PROXY-036](behaviour/proxy.md#L323)
- [REQ-PROXY-037](behaviour/proxy.md#L326)
- [REQ-PROXY-038](behaviour/proxy.md#L330)
- [REQ-PROXY-039](behaviour/proxy.md#L335)
- [REQ-PROXY-040](behaviour/proxy.md#L338)
- [REQ-PROXY-041](behaviour/proxy.md#L341)
- [REQ-PROXY-042](behaviour/proxy.md#L343)
- [REQ-PROXY-043](behaviour/proxy.md#L346)
- [REQ-PYPI-001](behaviour/pypi.md#L89)
- [REQ-PYPI-002](behaviour/pypi.md#L94)
- [REQ-PYPI-003](behaviour/pypi.md#L100)
- [REQ-PYPI-004](behaviour/pypi.md#L106)
- [REQ-PYPI-005](behaviour/pypi.md#L112)
- [REQ-PYPI-006](behaviour/pypi.md#L117)
- [REQ-PYPI-007](behaviour/pypi.md#L123)
- [REQ-PYPI-008](behaviour/pypi.md#L129)
- [REQ-PYPI-009](behaviour/pypi.md#L133)
- [REQ-PYPI-010](behaviour/pypi.md#L137)
- [REQ-PYPI-011](behaviour/pypi.md#L145)
- [REQ-PYPI-012](behaviour/pypi.md#L149)
- [REQ-PYPI-013](behaviour/pypi.md#L153)
- [REQ-PYPI-014](behaviour/pypi.md#L167)
- [REQ-PYPI-015](behaviour/pypi.md#L171)
- [REQ-PYPI-016](behaviour/pypi.md#L174)
- [REQ-PYPI-017](behaviour/pypi.md#L179)
- [REQ-PYPI-018](behaviour/pypi.md#L182)
- [REQ-PYPI-019](behaviour/pypi.md#L187)
- [REQ-PYPI-020](behaviour/pypi.md#L190)
- [REQ-PYPI-021](behaviour/pypi.md#L193)
- [REQ-PYPI-022](behaviour/pypi.md#L196)
- [REQ-PYPI-023](behaviour/pypi.md#L199)
- [REQ-PYPI-024](behaviour/pypi.md#L202)
- [REQ-PYPI-025](behaviour/pypi.md#L249)
- [REQ-PYPI-026](behaviour/pypi.md#L218)
- [REQ-PYPI-027](behaviour/pypi.md#L224)
- [REQ-PYPI-028](behaviour/pypi.md#L228)
- [REQ-PYPI-029](behaviour/pypi.md#L235)
- [REQ-PYPI-030](behaviour/pypi.md#L240)
- [REQ-PYPI-031](behaviour/pypi.md#L244)
- [REQ-PYPI-032](behaviour/pypi.md#L249)
- [REQ-PYPI-033](behaviour/pypi.md#L254)
- [REQ-PYPI-034](behaviour/pypi.md#L258)
- [REQ-PYPI-035](behaviour/pypi.md#L262)
- [REQ-PYPI-036](behaviour/pypi.md#L267)
- [REQ-PYPI-037](behaviour/pypi.md#L271)
- [REQ-PYPI-038](behaviour/pypi.md#L274)
- [REQ-PYPI-039](behaviour/pypi.md#L279)
- [REQ-PYPI-040](behaviour/pypi.md#L282)
- [REQ-PYPI-041](behaviour/pypi.md#L286)
- [REQ-PYPI-042](behaviour/pypi.md#L289)
- [REQ-REPOS-001](behaviour/repos.md#L99)
- [REQ-REPOS-002](behaviour/repos.md#L106)
- [REQ-REPOS-003](behaviour/repos.md#L113)
- [REQ-REPOS-004](behaviour/repos.md#L118)
- [REQ-REPOS-005](behaviour/repos.md#L122)
- [REQ-REPOS-006](behaviour/repos.md#L126)
- [REQ-REPOS-007](behaviour/repos.md#L131)
- [REQ-REPOS-008](behaviour/repos.md#L137)
- [REQ-REPOS-009](behaviour/repos.md#L141)
- [REQ-REPOS-010](behaviour/repos.md#L144)
- [REQ-REPOS-011](behaviour/repos.md#L151)
- [REQ-REPOS-012](behaviour/repos.md#L180)
- [REQ-REPOS-013](behaviour/repos.md#L184)
- [REQ-REPOS-014](behaviour/repos.md#L188)
- [REQ-REPOS-015](behaviour/repos.md#L191)
- [REQ-REPOS-016](behaviour/repos.md#L196)
- [REQ-REPOS-017](behaviour/repos.md#L202)
- [REQ-REPOS-018](behaviour/repos.md#L206)
- [REQ-REPOS-019](behaviour/repos.md#L156)
- [REQ-REPOS-020](behaviour/repos.md#L162)
- [REQ-REPOS-021](behaviour/repos.md#L166)
- [REQ-REPOS-022](behaviour/repos.md#L173)
- [REQ-REPOS-023](behaviour/repos.md#L211)
- [REQ-REPOS-024](behaviour/repos.md#L216)
- [REQ-REPOS-025](behaviour/repos.md#L219)
- [REQ-REPOS-026](behaviour/repos.md#L226)
- [REQ-REPOS-027](behaviour/repos.md#L234)
- [REQ-REPOS-028](behaviour/repos.md#L237)
- [REQ-REPOS-029](behaviour/repos.md#L243)
- [REQ-REPOS-030](behaviour/repos.md#L246)
- [REQ-REPOS-031](behaviour/repos.md#L252)
- [REQ-REPOS-032](behaviour/repos.md#L259)
- [REQ-REPOS-033](behaviour/repos.md#L265)
- [REQ-REPOS-034](behaviour/repos.md#L271)
- [REQ-REPOS-035](behaviour/repos.md#L275)
- [REQ-REPOS-036](behaviour/repos.md#L280)
- [REQ-REPOS-037](behaviour/repos.md#L289)
- [REQ-REPOS-038](behaviour/repos.md#L295)
- [REQ-REPOS-039](behaviour/repos.md#L300)
- [REQ-REPOS-040](behaviour/repos.md#L305)
- [REQ-REPOS-041](behaviour/repos.md#L311)
- [REQ-REPOS-042](behaviour/repos.md#L316)
- [REQ-REPOS-043](behaviour/repos.md#L320)
- [REQ-REPOS-044](behaviour/repos.md#L325)
- [REQ-REPOS-045](behaviour/repos.md#L330)
- [REQ-REPOS-046](behaviour/repos.md#L334)
- [REQ-REPOS-047](behaviour/repos.md#L337)
- [REQ-REPOS-048](behaviour/repos.md#L340)
- [REQ-REPOS-049](behaviour/repos.md#L343)
- [REQ-REPOS-050](behaviour/repos.md#L346)
- [REQ-REPOS-051](behaviour/repos.md#L350)
- [REQ-REPOS-052](behaviour/repos.md#L354)
- [REQ-REPOS-053](behaviour/repos.md#L357)
- [REQ-SCAN-001](behaviour/scan.md#L120)
- [REQ-SCAN-002](behaviour/scan.md#L126)
- [REQ-SCAN-004](behaviour/scan.md#L132)
- [REQ-SCAN-005](behaviour/scan.md#L136)
- [REQ-SCAN-006](behaviour/scan.md#L140)
- [REQ-SCAN-010](behaviour/scan.md#L146)
- [REQ-SCAN-011](behaviour/scan.md#L154)
- [REQ-SCAN-012](behaviour/scan.md#L159)
- [REQ-SCAN-013](behaviour/scan.md#L165)
- [REQ-SCAN-015](behaviour/scan.md#L178)
- [REQ-SCAN-016](behaviour/scan.md#L184)
- [REQ-SCAN-020](behaviour/scan.md#L194)
- [REQ-SCAN-021](behaviour/scan.md#L205)
- [REQ-SCAN-022](behaviour/scan.md#L209)
- [REQ-SCAN-024](behaviour/scan.md#L215)
- [REQ-SCAN-025](behaviour/scan.md#L221)
- [REQ-SCAN-026](behaviour/scan.md#L226)
- [REQ-SCAN-030](behaviour/scan.md#L234)
- [REQ-SCAN-031](behaviour/scan.md#L241)
- [REQ-SCAN-032](behaviour/scan.md#L249)
- [REQ-SCAN-033](behaviour/scan.md#L254)
- [REQ-SCAN-034](behaviour/scan.md#L260)
- [REQ-SCAN-035](behaviour/scan.md#L266)
- [REQ-SCAN-040](behaviour/scan.md#L274)
- [REQ-SCAN-041](behaviour/scan.md#L281)
- [REQ-SCAN-043](behaviour/scan.md#L290)
- [REQ-SCAN-044](behaviour/scan.md#L294)
- [REQ-SCAN-045](behaviour/scan.md#L302)
- [REQ-SCAN-046](behaviour/scan.md#L311)
- [REQ-SCAN-047](behaviour/scan.md#L320)
- [REQ-SCAN-048](behaviour/scan.md#L325)
- [REQ-SCAN-049](behaviour/scan.md#L329)
- [REQ-SCAN-050](behaviour/scan.md#L333)
- [REQ-SCAN-055](behaviour/scan.md#L340)
- [REQ-SCAN-056](behaviour/scan.md#L346)
- [REQ-SCAN-058](behaviour/scan.md#L357)
- [REQ-SCAN-060](behaviour/scan.md#L365)
- [REQ-SCAN-061](behaviour/scan.md#L372)
- [REQ-SCAN-062](behaviour/scan.md#L382)
- [REQ-SCAN-063](behaviour/scan.md#L388)
- [REQ-SCAN-064](behaviour/scan.md#L397)
- [REQ-SCAN-070](behaviour/scan.md#L402)
- [REQ-SCAN-071](behaviour/scan.md#L403)
- [REQ-SCAN-072](behaviour/scan.md#L404)
- [REQ-SCAN-073](behaviour/scan.md#L406)
- [REQ-SCAN-074](behaviour/scan.md#L407)
- [REQ-SCAN-075](behaviour/scan.md#L409)
- [REQ-SCAN-076](behaviour/scan.md#L410)
- [REQ-SCAN-077](behaviour/scan.md#L411)
- [REQ-SCAN-078](behaviour/scan.md#L252)
- [REQ-SECURITY-001](behaviour/security.md#L109)
- [REQ-SECURITY-002](behaviour/security.md#L112)
- [REQ-SECURITY-003](behaviour/security.md#L117)
- [REQ-SECURITY-004](behaviour/security.md#L121)
- [REQ-SECURITY-005](behaviour/security.md#L125)
- [REQ-SECURITY-006](behaviour/security.md#L132)
- [REQ-SECURITY-007](behaviour/security.md#L139)
- [REQ-SECURITY-008](behaviour/security.md#L145)
- [REQ-SECURITY-009](behaviour/security.md#L152)
- [REQ-SECURITY-010](behaviour/security.md#L156)
- [REQ-SECURITY-011](behaviour/security.md#L159)
- [REQ-SECURITY-012](behaviour/security.md#L166)
- [REQ-SECURITY-013](behaviour/security.md#L170)
- [REQ-SECURITY-014](behaviour/security.md#L176)
- [REQ-SECURITY-015](behaviour/security.md#L183)
- [REQ-SECURITY-016](behaviour/security.md#L188)
- [REQ-SECURITY-017](behaviour/security.md#L194)
- [REQ-SECURITY-018](behaviour/security.md#L201)
- [REQ-SECURITY-019](behaviour/security.md#L205)
- [REQ-SECURITY-020](behaviour/security.md#L209)
- [REQ-SECURITY-021](behaviour/security.md#L215)
- [REQ-SECURITY-022](behaviour/security.md#L219)
- [REQ-SECURITY-023](behaviour/security.md#L223)
- [REQ-SECURITY-024](behaviour/security.md#L228)
- [REQ-SECURITY-025](behaviour/security.md#L233)
- [REQ-SECURITY-026](behaviour/security.md#L242)
- [REQ-SECURITY-027](behaviour/security.md#L247)
- [REQ-SECURITY-028](behaviour/security.md#L252)
- [REQ-SECURITY-029](behaviour/security.md#L256)
- [REQ-SECURITY-030](behaviour/security.md#L261)
- [REQ-SECURITY-031](behaviour/security.md#L265)
- [REQ-SECURITY-032](behaviour/security.md#L270)
- [REQ-SECURITY-033](behaviour/security.md#L274)
- [REQ-SECURITY-034](behaviour/security.md#L287)
- [REQ-SECURITY-035](behaviour/security.md#L287)
- [REQ-SECURITY-036](behaviour/security.md#L292)
- [REQ-SECURITY-037](behaviour/security.md#L298)
- [REQ-SECURITY-038](behaviour/security.md#L301)
- [REQ-SECURITY-039](behaviour/security.md#L306)
- [REQ-SECURITY-040](behaviour/security.md#L317)
- [REQ-SECURITY-041](behaviour/security.md#L327)
- [REQ-SECURITY-042](behaviour/security.md#L332)
- [REQ-SECURITY-043](behaviour/security.md#L338)
- [REQ-SECURITY-044](behaviour/security.md#L342)
- [REQ-SECURITY-045](behaviour/security.md#L346)
- [REQ-SECURITY-046](behaviour/security.md#L349)
- [REQ-SECURITY-047](behaviour/security.md#L353)
- [REQ-SECURITY-048](behaviour/security.md#L356)
- [REQ-SECURITY-049](behaviour/security.md#L359)
- [REQ-SECURITY-050](behaviour/security.md#L362)
- [REQ-SECURITY-051](behaviour/security.md#L365)
- [REQ-SECURITY-052](behaviour/security.md#L370)
- [REQ-TF-001](behaviour/terraform.md#L130)
- [REQ-TF-002](behaviour/terraform.md#L121)
- [REQ-TF-003](behaviour/terraform.md#L123)
- [REQ-TF-004](behaviour/terraform.md#L126)
- [REQ-TF-005](behaviour/terraform.md#L130)
- [REQ-TF-006](behaviour/terraform.md#L138)
- [REQ-TF-007](behaviour/terraform.md#L146)
- [REQ-TF-008](behaviour/terraform.md#L152)
- [REQ-TF-009](behaviour/terraform.md#L165)
- [REQ-TF-010](behaviour/terraform.md#L195)
- [REQ-TF-011](behaviour/terraform.md#L195)
- [REQ-TF-012](behaviour/terraform.md#L199)
- [REQ-TF-013](behaviour/terraform.md#L210)
- [REQ-TF-014](behaviour/terraform.md#L227)
- [REQ-TF-015](behaviour/terraform.md#L232)
- [REQ-TF-016](behaviour/terraform.md#L95)
- [REQ-TF-017](behaviour/terraform.md#L132)
- [REQ-TF-018](behaviour/terraform.md#L238)
- [REQ-TF-019](behaviour/terraform.md#L99)
- [REQ-TF-020](behaviour/terraform.md#L105)
- [REQ-TF-021](behaviour/terraform.md#L182)
- [REQ-TF-022](behaviour/terraform.md#L222)
- [REQ-TF-023](behaviour/terraform.md#L216)
- [REQ-TF-024](behaviour/terraform.md#L175)
