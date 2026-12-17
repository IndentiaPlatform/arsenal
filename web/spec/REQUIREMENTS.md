# Arsenal Web — functional baseline and acceptance

Baseline 257f561, before the workbench redesign. The [full index](INDEX.md) enumerates 351 screen requirements, 682 API entries and 462 distinct behaviour references. The original [plan](../PLAN.md) put 226 screen IDs in 53 tasks and deferred 125. That classification predates changes to models, governance, distribution and runtime. See the [delivery notes](DELIVERY.md) and the [per-URL checks](SCREENS.md) for implementation progress. The original classification is historical. Run `node scripts/inventory.mjs --check` to check traceability. Exact method/path matches use the [client manifest](../src/api/backend-routes.json) with parameter names normalised. The baseline lists 282 served and 41 gated calls. A missing match may indicate a different path, a backend-only operation or an absent feature. Live acceptance requires separate runtime checks.

The comparison uses the [JFrog product overview](https://docs.jfrog.com/setup/docs/get-started), [interface](https://docs.jfrog.com/setup/docs/jfrog-platform-interface), [integrations](https://docs.jfrog.com/administration/docs/jfrog-platform-integrations) and [federation](https://docs.jfrog.com/administration/docs/jfrog-platform-federation). Product names describe compatibility targets. Editions, hosted services and proprietary data vary. Do not equate this snapshot with every release or entitlement.

## Modules and required user journeys

Each row defines acceptance for the module. Existing means preserve and retest a UI entry point. Partial means an entry point covers a subset. Gap means no dedicated baseline screen. External means another client or service must participate. All four are requirements.

| ID | Module | Acceptance | Baseline |
|---|---|---|---|
| A01 | Workspace | Navigate by keyboard, scope a project, deep-link and return with back/forward. Search commands and resources. Switch language and theme. | Existing |
| A02 | Sessions | Local sign-in, explicit gateway, provider selection, challenge/enrolment, safe return, refresh, sign-out, expiry and recovery. | Existing |
| A03 | Identity providers | Create, review, edit, activate, disable and remove OIDC providers. Support multiple issuers. Preserve an unchanged secret. Register exact redirect URI and verify a round trip. LDAP, SAML, SCIM, Crowd, HTTP SSO, CI OIDC and IAM have separate trust boundaries. | Partial, no OIDC admin |
| A04 | Access | Create, edit and deactivate users, manage groups, global/project roles, repository/build permissions, tokens, certificates, signing keys and service accounts. Confirm destructive acts. | Partial |
| A05 | Projects | Project dashboards, quotas, members, roles, assigned/shared repositories, environments, migration, stages and lifecycle. | Partial |
| R01 | Artifacts | Navigate tree, path and archive. Inspect metadata, properties, checksums, stats, package details, permissions, dependencies and build links. Upload with progress, copy, move, download, delete, restore. | Existing, gated operations |
| R02 | Packages | Filter ecosystems and packages, inspect versions and dependency graph, copy client commands. Cover format-specific metadata and setup for every registered ecosystem. | Partial |
| R03 | Search | Quick and advanced queries, pattern, checksum, date, archive, GAVC, properties and AQL, result navigation and errors. | Existing |
| R04 | Repositories | List, filter, create, edit and remove local, remote, virtual and federated repositories. Configure members, routing, proxy, layouts and authentication. | Partial |
| R05 | Replication and sites | Replication rules, federation membership, connection state, failures and replay, peer pairing, platform topology, cross-site identity and project sync. | Partial |
| R06 | Storage lifecycle | Cleanup rules and dry runs, trash, GC, archive/restore, cold storage, retention, integrity, repository/system export and backup. | Partial |
| B01 | Build info | Inspect names and runs, modules, dependencies, environment and source, compare and promote, attach evidence and trace produced artifacts. | Partial |
| B02 | Releases | Create immutable bundles, inspect versions, stages, tags, evidence, promote and export/import. Legacy v1 and v2 require separate compatibility checks. | Partial |
| B03 | Distribution | Inspect edges, plan targets, preview, transfer, verify receipt, retry and revoke. Preheat OCI via Dragonfly and retrieve job status. | Partial, distribution preview only |
| B04 | Governance / AppTrust | Manage applications, policy scope, release evidence, evaluations, rule outcomes, waivers, compliance and audit events. | Partial |
| S01 | Scanning / Xray | See indexed resources, trigger supported scans, inspect components, CVEs, licenses, severity, fixes and impact, trace back to source. | Gap |
| S02 | Enforcement | Inspect and manage watches, policies and ignore rules, violations, exception reasons and expiry. Enforce downloads server side. | Gap |
| S03 | SBOM and audit | List and create reports, inspect/export SBOM, VEX, licenses, sign and verify attestations. Never invent vendor research or a safe version. | Gap |
| S04 | Curation / Catalog | Review upstream policy decisions, blocked packages, exceptions, quarantines, age gates, quality gates and release approvals. | Gap |
| S05 | Advanced Security | Surface contextual analysis, malicious packages, secrets, IaC, SAST, source and binary findings where scanner evidence exists. IDE, PR and Frogbot flows require external adapters. | External / gap |
| S06 | Runtime | Register clusters, inspect inventory, correlate deployed digests and findings, filter exposure, inspect collection health and runtime policy actions. | Partial |
| M01 | Model hub | Choose a configured HF-compatible source and destination, model ID and revision. Start, track, cancel and retry sync. Review snapshot hashes, metadata, evidence and release/revoke decisions. Keep upstream tokens server-side. | Existing, optional service |
| M02 | AI / ML | Catalog and govern models, datasets, model versions, MCP servers and AI assets. Training, serving, experiments and inference monitoring require provider services. | Partial / external |
| I01 | Automation | Register webhooks, inspect delivery and retry. List, edit, test and deploy Workers. Inspect plugins, metadata GraphQL queries and integration credentials. | Partial |
| I02 | Developer clients | Set up package managers, CLI, CI, VCS, IDE, device/browser sign-in and build metadata. Jenkins/Bamboo and IDE settings belong to those clients. | Partial / external |
| I03 | Connected devices | Fleet inventory, software rollout, controls, OTA monitoring and rollback require a device control plane. | External / gap |
| O01 | Monitoring | Service readiness, storage, usage and trends, quotas, audit, federation health, logs, alerts, support bundles and incident context. | Partial |
| O02 | System | Settings, proxies, mail, transport, backups, maintenance, licensing, installation, upgrades and observability integrations. Preserve infrastructure ownership. | Partial / external |

## Non-functional requirements

- UX01. Dark by default. No motion, including skeletons, overlays and spinners. Compact workbench with persistent commands, grouped destinations, breadcrumbs, responsive navigation and a quiet attribution in the footer. Arsenal is the only header brand. Keyboard focus, semantic labels, text status, high contrast, readable overflow, English and Dutch.
- UX02. Keep role and project scope explicit. Label global figures. Never present missing data as zero. Handle pending, empty, forbidden, unavailable, partial and retry states. Do not expose administrative data by filtering it on the client.
- UX03. Standalone deployment must work without the stack, a launcher, a gateway session, private service URLs or a sibling checkout. A stack deployment may opt into its session gateway. Both support local fallback and OIDC independently. No production mock data.
- ID01. Support [ZITADEL](https://zitadel.com/docs/apis/openidoauth/endpoints) with issuer https://auth.indentia.ai, [Keycloak](https://www.keycloak.org/securing-apps/oidc-layers) with an HTTPS realm issuer, and generic OIDC discovery. Backend owns state, code exchange and client credentials. No provider secret in build flags, logs, URLs, persisted client state or fixtures. Verify the callback URL against the public backend origin. Test denial, expired callback and MFA as well as success.
- QA01. Require frozen install, type checking, guarded client route inventory, lint, component and browser tests with deterministic fixtures. Record live provider, scanner, storage, fleet and federation checks separately. A mocked exchange cannot prove a customer realm login.
