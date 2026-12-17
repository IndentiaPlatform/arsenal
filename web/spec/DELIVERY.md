# Web coverage on IndentiaDB

The current target is the native IndentiaDB registry. The web client selects
its workspace from the authenticated session. The standalone application
opens at `/`. Model hub at `/admin/models` uses that same origin, identity and
database. Neither a second application nor a PostgreSQL service is required.

The [screen checks](SCREENS.md) record individual URLs. The [requirements](REQUIREMENTS.md)
and [capability index](INDEX.md) describe the broader target, including
[JFrog platform workflows](https://docs.jfrog.com/setup/docs/get-started) and
[Sonatype Nexus cleanup policies](https://help.sonatype.com/en/cleanup-policies.html).
There is no complete feature parity with either product.

## What operators can do

The middle column describes the native web client. The right column separates
work that still needs a CLI, configuration, a different service or the legacy
compatibility backend. The browser demo simulates that broader workspace.
An unavailable URL shows a return link and makes no legacy API calls.

| ID and module | IndentiaDB web client | Outside the native UI |
| --- | --- | --- |
| A01 Workspace | Dark and light themes, Dutch and English, search, folding navigation and version footer | Project switching and the overview dashboard use compatibility APIs. |
| A02 Sessions | Account key or OIDC login, return to the requested page, cookie refresh and logout | Configure MFA at the issuer. The separate gateway session adapter requires the legacy backend. |
| A03 Identity providers | View the configured issuer entry and redirect URI | Configure one issuer and subject bindings on the server. Multiple providers, editing and group provisioning use legacy APIs. |
| A04 Access | Inspect current repository grants and administrative status | Provision, grant, rotate or disable accounts with the [operator CLI](../../registry/cli.mjs). No native user, role, group, certificate or token editor. |
| A05 Projects | No project administration | Dashboards, membership, quotas, sharing, stages and environments require compatibility services. |
| R01 Artifacts | Find files, open repository and file links, inspect size, digest and quarantine, upload, download and confirm digest-bound deletion | No native archive browser, property editor, copy, move or trash restoration. Manual file release and rejection use the CLI. |
| R02 Packages | Generic files and the model catalog | Format-specific package indexing, version views and dependency graphs are separate from file storage. |
| R03 Search | File name patterns, quick search, paths, SHA-256 and repository scope | No native AQL, GAVC, archive, date or property queries. |
| R04 Repositories | Scope file operations by repository | Local, proxy, virtual and federated configuration editors require compatibility services. |
| R05 Replication and sites | Model import from approved sources | No site pairing, federation, synchronization rules or retry console. |
| R06 Storage lifecycle | Integrity jobs and file removal | No lifecycle policy editor, garbage collection, backup, archive or restore console. |
| B01 Build info | Rebuild impact report from a published inventory | Build runs, modules, comparison and promotion require build services. |
| B02 Releases | Review, release and revoke model snapshots | No release bundle creation, lifecycle or export. |
| B03 Distribution | No general edge distribution | The compatibility client previews targets and requests Dragonfly preheat. A preview does not transfer a release. |
| B04 Governance | Attach model evaluation digests and review snapshot decisions | Application policy evaluations, rule outcomes and waivers use legacy services. Manual facts require independent verification. |
| S01 Scanning | Inspect inventory impact by application, rebuild or supplier | Inventory publication does not run a scanner. The scan queue, findings and risk acceptance UI targets compatibility APIs. |
| S02 Enforcement | View file availability and model release state | No native policy, watch, violation or exception editor. Decisions and access checks are enforced by the server. |
| S03 SBOM and audit | List published revisions, run or queue five reports, inspect results including licenses and rejected items | SBOM generation, signing, attestations and report archives require additional services. |
| S04 Curation | Inspect quarantine and rejected records, review models | File quarantine decisions use the CLI. The staged package queue uses legacy APIs. |
| S05 Advanced Security | No dedicated analysis workspace | Contextual, source and binary analysis, IDE and pull request integrations require external providers. |
| S06 Runtime | No cluster workspace | Cluster inventory, workloads and findings require runtime collectors and compatible APIs. |
| M01 Model hub | Select a configured source, repository, model and revision. Start, monitor or cancel a sync. Inspect the manifest, attach evidence and download released files subject to grants. Administrators control releases. | Configure endpoints and inject upstream tokens on the server. Client uploads, scheduling and storage configuration are separate. |
| M02 AI and ML | Browse model snapshots | No dataset, MCP server, training, experiment, serving or inference console. |
| I01 Automation | Submit and inspect integrity, inventory publication and report jobs | Start the worker outside the UI. No native webhook, plugin, scripting or integration credential editor. |
| I02 Developer clients | Download artifacts and released model files | Configure package managers, Hugging Face uploads, Git, CLI, CI and IDE integrations in those clients. |
| I03 Connected devices | No device console | Fleet enrollment, OTA control, monitoring and rollback require a device service. |
| O01 Monitoring | Inspect jobs, state, attempts and individual results | No native service dashboard, system logs, quotas, audit export or support bundles. |
| O02 System | Inspect the build version and sign-in configuration | Server settings, proxy, mail, upgrades and infrastructure remain operator tasks. |

## Evidence and limits

- [Browser checks](SCREENS.md) cover 105 native URL examples and 102 demo
  examples on desktop and mobile. The 19 available native examples include
  authentication, aliases and alternative file paths. The 86 others include
  one deliberate unknown URL. These counts do not measure feature parity.
- [Native journeys](../scripts/native-journeys.mjs) use a disposable tenant
  on a real local IndentiaDB instance, the native API and the queue worker.
  They verify sign-in, downloads and hashes, a held upload, inventory publication,
  five reports against the example graph, a queued report, model sync, evidence,
  release, download, revocation and logout. The issuer and three-file model
  source are local test services. Live MatrixHub, ZITADEL, Keycloak, external
  storage and a deployed Stack remain unverified.
- [OIDC checks](../scripts/native-oidc.mjs) run the native API with test issuers
  and simulated database replies to cover both successful and rejected logins.
  [Compatibility checks](../scripts/oidc-browser.mjs) simulate the backend.
  The 60 browser tests against fixtures exercise selected workflows. They do
  not prove each mutation, role, locale or external service works in production.
- The [original manifest](../src/api/backend-routes.json) records 282 served
  and 41 gated client calls. [46 additional method and path pairs](../src/api/source-routes.json)
  are checked against Rust declarations. Those 369 calls span both runtimes.
  A registered handler does not establish deployment, permission or successful execution.

The [standalone build](../README.md#build-and-serve) runs independently of the
Stack. Public source builds still require a distributable version of the
private design library or a replacement. This change does not publish it.
