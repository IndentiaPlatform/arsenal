# Arsenal

[![CI](https://github.com/IndentiaPlatform/arsenal/actions/workflows/ci.yml/badge.svg)](https://github.com/IndentiaPlatform/arsenal/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.75%2B-orange.svg)](https://www.rust-lang.org/)

An enterprise-grade, open-source artifact registry supporting **45+ package formats**. Built with Rust.

Visit the [Arsenal website](https://arsenal.indentia.ai/) for an overview of Arsenal and its documentation.

One product for what JFrog, Nexus, Harbor, Quay and MatrixHub each do in part. See
[how Arsenal compares](#how-arsenal-compares).

Arsenal works with the free **IndentiaDB Community Edition** (no longer a trial; no license key required).

## Try it in five minutes

```sh
git clone https://github.com/IndentiaPlatform/arsenal
cd arsenal
docker compose up -d
docker compose exec backend head -n1 /data/storage/admin.password
```

Open <https://localhost:30443>, accept the self-signed certificate and sign in
as `admin` with that password. The stack runs IndentiaDB, the backend, the
Trivy and OpenSCAP scanners and the web UI. Nothing needs to be configured
first; the JWT and webhook secrets are generated on the first start. Images
that are not published for your version are built from the checkout, which
takes 20 to 40 minutes the first time. See [the quick start](#rust-distribution-quick-start)
for details and the production checklist.

> **IndentiaDB Community Edition.** Arsenal works with the free **IndentiaDB
> Community Edition** — this is no longer a time-limited trial, and no license
> key is required. The bundled database is
> `ghcr.io/indentiaplatform/indentiadb:d4158d123e6e58f2fcc262f6366ffe9a2c65f64f`, pinned by commit so
> every `docker compose up` runs the same build, on amd64 and arm64. If the
> package is not public for your account, run `docker login ghcr.io` first. Set
> `INDENTIADB_IMAGE` to use another build or a mirror.

## Screenshots

[![Arsenal dashboard showing storage, repositories, recent packages and container images](docs/screenshots/overview-live.png)](docs/screenshots/overview-live.png)

| Artifact browser | Model catalog |
| --- | --- |
| [![Browse Maven, Docker, PyPI and npm repositories in Arsenal](docs/screenshots/artifacts.png)](docs/screenshots/artifacts.png) | [![Browse model repositories, tags and access levels in Arsenal](docs/screenshots/models.png)](docs/screenshots/models.png) |

## Rust distribution highlights

- **45+ Package Formats** - Native protocol support for Maven, PyPI, NPM, Docker/OCI, Cargo, Go, Helm, and 38 more
- **IndentiaDB Community Edition** - Uses the free Community Edition of IndentiaDB, with no license key or trial expiry
- **WASM Plugin System** - Extend with custom format handlers via WebAssembly (WIT-based, Wasmtime runtime)
- **Security Scanning** - Automated vulnerability detection with Trivy and Grype, policy engine, quarantine workflow
- **[Registry operations](docs/registry-operations.md)** - Dragonfly image preheat, Xray-compatible reports, governance and runtime inventory. See [third-party data notices](THIRD_PARTY_NOTICES).
- **Hardened Containers** - All images built on [DISA STIG](https://www.cyber.mil/stigs/)-approved Red Hat UBI 9 base images, non-root execution, no shell or package manager in runtime
- **[Borg Replication](#borg-replication)** - Pull images and packages locally while replication catches up. Arsenal can reuse verified downloads instead of sending the same bytes across sites twice.
- **Full-Text Search** - Access-controlled quick search with an optional IndentiaDB index
- **Multi-Auth** - JWT, OpenID Connect, LDAP, SAML 2.0, and API token support
- **Artifactory Migration** - Built-in tooling to migrate repositories, artifacts, and permissions from JFrog Artifactory
- **Artifact Signing** - GPG and RSA signing integrated into Debian, RPM, Alpine, Pacman, and Conda handlers

## How Arsenal compares

This comparison covers package registries, container registries and model hubs.
Arsenal's full and native runtimes have different capabilities. The table names
the operations it compares, including workflows that Arsenal only partly
supports or lacks. Follow the linked guides for runtime, setup and edition
requirements. API compatibility covers the operations documented for each API.

✅ included · 💲 paid edition or add-on · 🟡 partly supported · — unavailable or undocumented · ? unverified

### Features

| Feature | Arsenal | JFrog | Nexus | Harbor | Quay | MatrixHub |
| --- | :-: | :-: | :-: | :-: | :-: | :-: |
| **Product** | | | | | | |
| Full product is open source under Apache-2.0 | ✅ | — | — | ✅ | ✅ | ✅ |
| No paid edition needed for any feature it has | ✅ | — | — | ✅ | ✅ | ✅ |
| Packages, containers and AI models in one product | ✅ | 💲 | 🟡 | — | — | — |
| Speaks the Artifactory REST API | ✅ | ✅ | — | — | — | — |
| Speaks the Nexus REST API | ✅ | — | ✅ | — | — | — |
| [Harbor REST v2.0 projects, images, tags, labels and robots](docs/harbor-api.md) | ✅ | — | — | ✅ | — | — |
| **Repositories** | | | | | | |
| Hosted repositories | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Proxy with cache for upstream registries | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Virtual (group) repositories | ✅ | ✅ | ✅ | — | — | — |
| Repository configuration export and import with a dry run | ✅ | 🟡 | — | — | — | — |
| Sealed, cache-only mode for air-gapped sites | ✅ | 🟡 | 🟡 | — | — | — |
| Trash or restore of deleted content | ✅ | ✅ | 💲 | — | ✅ | — |
| Retention and cleanup policies | ✅ | ✅ | ✅ | ✅ | ✅ | — |
| Policy-driven cold storage with metadata-preserving restore [2] | — | 💲 | ? | ? | ? | ? |
| Garbage collection | ✅ | ✅ | ✅ | ✅ | ✅ | — |
| Storage quotas | ✅ | ✅ | 🟡 | ✅ | ✅ | — |
| Custom formats through sandboxed WASM plugins | ✅ | — | — | — | — | — |
| **Containers** | | | | | | |
| Docker and OCI images | ✅ | ✅ | ✅ | ✅ | ✅ | — |
| OCI referrers API | ✅ | ✅ | ✅ (3.94+) [3] | ✅ | ✅ | — |
| A port per Docker repository, as in Nexus | ✅ | 🟡 | ✅ | — | — | — |
| [Prevent overwrites of published tags in hosted OCI repositories](docs/registry-policies.md) | ✅ | ? | ✅ (3.94+) [3] | ✅ | ✅ | — |
| [Require trusted Cosign signatures on hosted pulls](docs/registry-policies.md) | ✅ | — | — | ✅ | — | — |
| [Peer-to-peer preheat with Dragonfly Manager](docs/registry-distribution.md) | ✅ | 💲 | — | ✅ | — | — |
| [Dockerfile builds on GitLab runners with Buildah](docs/registry-builds.md) | ✅ | — | — | — | ✅ | — |
| Incus and LXC images | ✅ | — | — | — | — | — |
| **AI and agents** | | | | | | |
| Hugging Face proxy | ✅ | 💲 | ✅ | — | — | ✅ |
| Host your own models | ✅ | 💲 | — | — | — | ✅ |
| Datasets with a viewer [1] | ✅ | — | — | — | — | — |
| Git access to model repositories [1] | ✅ | — | — | — | — | ✅ |
| Ollama and LM Studio endpoints [1] | ✅ | — | — | — | — | — |
| Scan model files for unsafe pickle code | ✅ | 💲 | — | — | — | — |
| MCP server registry | ✅ | 💲 | — | — | — | — |
| Coding-agent plugin repositories | ✅ | 💲 | — | — | — | — |
| **Security and supply chain** | | | | | | |
| Vulnerability scanning | ✅ | 💲 | 💲 | ✅ | ✅ | — |
| Select an external scanner per project through a scanner adapter API [4] | — | ? | ? | ✅ | ? | ? |
| Risk reports for existing proxy contents (Nexus Repository Health Check) [5] | — | ? | ✅ | ? | ? | ? |
| Block upstream packages using a managed malware intelligence feed [6] | 🟡 | 💲 | 💲 | ? | ? | ? |
| Block downloads by policy | ✅ | 💲 | 💲 | ✅ | — | — |
| License policies | ✅ | 💲 | 💲 | — | — | — |
| SBOM generation | ✅ | 💲 | 💲 | ✅ | — | — |
| Quarantine | ✅ | 💲 | 💲 | — | — | — |
| Hold back packages that are too new | ✅ | 💲 | 💲 | — | — | — |
| Typosquat detection | ✅ | 💲 | 💲 | — | — | — |
| OpenSCAP compliance scans | ✅ | — | — | — | — | — |
| Xray-compatible policies, watches and reports | ✅ | 💲 | — | — | — | — |
| Promotion between stages | ✅ | 💲 | 💲 | — | — | — |
| Deliver signed release bundles to Edge nodes and verify at the destination [7] | 🟡 | 💲 | ? | ? | ? | ? |
| Build info | ✅ | ✅ | — | — | — | — |
| Knowledge graph of applications, images and suppliers | ✅ | — | — | — | — | — |
| **Access** | | | | | | |
| Roles and permissions | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| LDAP | ✅ | ✅ | ✅ | ✅ | ✅ | — |
| OpenID Connect sign-in | ✅ | 💲 | 💲 (Pro 3.86+ / Cloud) [3] | ✅ | ✅ | — |
| SAML 2.0 | ✅ | 💲 | 💲 | — | — | — |
| SCIM provisioning | ✅ | 💲 | — | — | — | — |
| Built-in two-factor sign-in | ✅ | ✅ | — | — | — | — |
| Secretless CI sign-in with OIDC | ✅ | ✅ | — | — | ✅ | — |
| Service or robot accounts | ✅ | ✅ | 💲 | ✅ | ✅ | ✅ |
| Audit log | ✅ | ✅ | ✅ | ✅ | ✅ | — |
| **Operations** | | | | | | |
| [Scheduled or event-driven replication between registry instances](docs/registry-reliability.md) [8] | ✅ | 💲 | 💲 | ✅ | ✅ | ✅ (models) |
| [Hosted OCI pull on local miss through a configured peer](#docker-and-oci-images) [8] | ✅ | ? | ? | ? | 🟡 (geo-replication) | ? |
| Scheduled pull mirroring of selected OCI images from external registries [9] | 🟡 | ? | ? | ✅ | ✅ | — |
| [Push replication to other OCI registries](docs/registry-distribution.md) | ✅ | — | — | ✅ | — | — |
| [External OCI replication that includes associated Cosign signatures](docs/registry-distribution.md) [9] | — | ? | ? | ✅ | ? | ? |
| [High availability with active nodes and shared storage](docs/registry-ha.md) | ✅ | 💲 | 💲 | ✅ | ✅ | — |
| [System-wide read-only mode](docs/registry-ha.md) | ✅ | — | ✅ | ✅ | ✅ | — |
| S3 object storage | ✅ | 💲 | ✅ | ✅ | ✅ | 🟡 |
| Google and Azure object storage | ✅ | 💲 | 💲 | ✅ | ✅ | — |
| Webhooks | ✅ | 💲 | ✅ | ✅ | ✅ | — |
| Prometheus metrics | ✅ | ✅ | ✅ | ✅ | ✅ | — |
| Query language (AQL) | ✅ | 💲 | — | — | — | — |
| Import from Artifactory and Nexus | ✅ | 🟡 | — | — | — | — |
| Helm chart | ✅ | ✅ | ✅ | ✅ | 🟡 | ✅ |

[1] These Arsenal features run in the native runtime (`ARSENAL_RUNTIME=indentiadb`). The other Arsenal entries describe the full runtime unless noted.

[2] JFrog [Cold Storage](https://docs.jfrog.com/administration/docs/cold-storage) archives artifacts by policy and preserves metadata for restore. Arsenal provides cleanup policies and trash restore.

[3] Sonatype documents [OCI repositories and referrers](https://help.sonatype.com/en/oci-repositories.html) from Nexus Repository 3.94, including hosted tag immutability, and [OIDC sign-in](https://help.sonatype.com/en/openid-connect.html) in Pro from 3.86 and in Cloud.

[4] Harbor supports [external scanner adapters and per-project scanner selection](https://goharbor.io/docs/main/administration/vulnerability-scanning/scan-individual-artifact/). Arsenal offers its own scanning integrations.

[5] Nexus [Repository Health Check](https://help.sonatype.com/en/repository-health-check.html) reports vulnerabilities and license risks in cached proxy components. Arsenal's [Nexus compatibility layer](backend/src/compat/nexus/repos/actions.rs) does not implement that service.

[6] [JFrog Curation](https://docs.jfrog.com/security/docs/curation-compliance-check) and [Sonatype Repository Firewall](https://help.sonatype.com/en/sonatype-malware-data.html) use managed threat intelligence. Arsenal supports policy checks, malware scanning and quarantine. Equivalence with those managed feeds is unverified.

[7] Arsenal supports optional bundle signing and an [Edge distribution preview](web/src/docs/content/en/supply-chain/legacy-releases.md). The preview sends no artifacts. [JFrog Distribution](https://docs.jfrog.com/artifactory/docs/jfrog-distribution) delivers bundles and verifies signatures at the receiving site.

[8] Replication connects distinct repositories and does not by itself provide site failover or mirror all configuration. See [JFrog Federation](https://docs.jfrog.com/artifactory/docs/federated-repositories), [Nexus Content Replication](https://help.sonatype.com/en/content-replication.html), [Quay mirroring and geo-replication](https://docs.redhat.com/en/documentation/red_hat_quay/3/epub/manage_red_hat_quay/mirroring-tag-patterns) and [MatrixHub model replication](https://matrixhub.ai/docs/overview/). Quay can use a remote copy within one geo-replicated registry. Arsenal peer fallback uses a configured proxy, and [Arsenal HA](docs/registry-ha.md) requires shared database and storage services.

[9] [Harbor replication](https://goharbor.io/docs/main/administration/configuring-replication/) supports filtered pull and push rules and copies associated Cosign signatures. [Quay mirroring](https://docs.redhat.com/en/documentation/red_hat_quay/3/epub/manage_red_hat_quay/mirroring-tag-patterns) can synchronize selected upstream tags on a schedule. Arsenal provides pull-through caching and Arsenal-to-Arsenal mirroring, plus separate manual and push-event OCI jobs for external destinations. [Those jobs](docs/registry-distribution.md) copy the image and its dependencies. Separate signatures, SBOMs and attestations need a separate transfer.

### Package formats

| Format | Arsenal | JFrog | Nexus | Harbor | Quay | MatrixHub |
| --- | :-: | :-: | :-: | :-: | :-: | :-: |
| Docker, OCI | ✅ | ✅ | ✅ | ✅ | ✅ | — |
| Helm (chart repository) | ✅ | ✅ | ✅ | — | — | — |
| Helm (OCI) | ✅ | ✅ | ✅ | ✅ | ✅ | — |
| Maven, Gradle | ✅ | ✅ | ✅ | — | — | — |
| sbt, Ivy | ✅ | ✅ | 🟡 | — | — | — |
| npm, Yarn, pnpm | ✅ | 💲 | ✅ | — | — | — |
| PyPI, Poetry | ✅ | 💲 | ✅ | — | — | — |
| NuGet | ✅ | 💲 | ✅ | — | — | — |
| Go | ✅ | 💲 | ✅ | — | — | — |
| Cargo | ✅ | 💲 | ✅ | — | — | — |
| RubyGems | ✅ | 💲 | ✅ | — | — | — |
| Composer | ✅ | 💲 | ✅ | — | — | — |
| Conan | ✅ | ✅ | ✅ | — | — | — |
| Conda | ✅ | 💲 | ✅ | — | — | — |
| CRAN | ✅ | 💲 | ✅ | — | — | — |
| Pub | ✅ | 💲 | ✅ | — | — | — |
| Swift | ✅ | 💲 | ✅ | — | — | — |
| CocoaPods | ✅ | 💲 | 🟡 | — | — | — |
| Hex | ✅ | 💲 | — | — | — | — |
| LuaRocks | ✅ | 💲 | — | — | — | — |
| CPAN | — | 💲 | — | — | — | — |
| Debian | ✅ | 💲 | ✅ | — | — | — |
| RPM | ✅ | 💲 | ✅ | — | — | — |
| Alpine | ✅ | 💲 | ✅ | — | — | — |
| Pacman | ✅ | — | — | — | — | — |
| Opkg | ✅ | 💲 | — | — | — | — |
| Nix | ✅ | 💲 | — | — | — | — |
| Terraform, OpenTofu | ✅ | 💲 | ✅ | — | — | — |
| Ansible | ✅ | 💲 | ✅ | — | — | — |
| Chef | ✅ | 💲 | — | — | — | — |
| Puppet | ✅ | 💲 | — | — | — | — |
| Vagrant | ✅ | 💲 | — | — | — | — |
| Bazel modules | ✅ | 💲 | — | — | — | — |
| Protobuf (Buf registry) | ✅ | — | — | — | — | — |
| Git LFS | ✅ | 💲 | ✅ | — | — | ✅ |
| Eclipse p2 | ✅ | 💲 | 🟡 | — | — | — |
| VS Code extensions | ✅ | 💲 | — | — | — | — |
| JetBrains plugins | ✅ | 💲 | — | — | — | — |
| Hugging Face models | ✅ | 💲 | 🟡 | — | — | ✅ |
| NVIDIA NIM | ✅ | 💲 | — | — | — | — |
| MCP servers | ✅ | 💲 | — | — | — | — |
| Generic files | ✅ | ✅ | ✅ | — | — | — |

### Only in Arsenal

Of these six, only Arsenal has:

- Custom formats through sandboxed WASM plugins
- Incus and LXC images
- Datasets with a viewer
- Ollama and LM Studio endpoints
- OpenSCAP compliance scans
- Knowledge graph of applications, images and suppliers

### Planning a registry migration

Start with the [registry migration checks](docs/registry-reliability.md).
Verify package resolution, an image push, a cache hit on the dependency step
and a pull by digest on the consuming site. A passing job can hide a retried
HTTP 503. Check the registry logs and the digest the container actually ran.

A [shared registry](docs/registry-ha.md) needs shared storage and IndentiaDB.
Independent sites use [asynchronous replication](#borg-replication). The [Harbor API guide](docs/harbor-api.md)
lists the supported resources and the [distribution guide](docs/registry-distribution.md)
explains what can move between registries. Verify any required vendor-specific
workflow separately before retiring its original service.

## Web workspace

The [web client](web/README.md) (Vite, React and `@indentia/ui`) runs as a
standalone static application or behind a gateway. `bash web/CHECK.sh` runs
its checks. The stock compose stack serves it from the `web` service. It supports local accounts and OpenID Connect. See the
[provider setup](web/README.md#connect-an-identity-provider) for Keycloak,
ZITADEL and other issuers. The [coverage notes](web/spec/DELIVERY.md)
describe the workflows available on each backend.

### Sign-in page modes

With an OpenID Connect or SAML provider configured, an administrator picks how
`/login` behaves under **Administration › Identity providers › Sign-in page**:

| Mode | What users see at `/login` |
| --- | --- |
| `form` (default) | The username and password form, plus a button per SSO provider |
| `sso` | Only the single sign-on buttons; the password form is hidden |
| `sso_redirect` | No sign-in page: the browser goes straight to the chosen provider |

`/login?local` always shows the full password form, so an administrator can
still sign in when the identity provider is down. After signing out, users see
the SSO button instead of being redirected straight back. The setting is
`login_page` in `PATCH /api/v1/admin/settings/system`, and every change is
audited. It falls back to `form` while no SSO provider is enabled.

### Metrics and the dashboard

**Administration → Dashboard** (`/admin/monitoring/dashboard`) shows requests
per minute, the 5xx error rate, p95 latency, downloads, uploads, failed
sign-ins, scans, storage against its quota, the database pool and the scan
queue, with charts of the last 24 hours. The history is kept in memory per
server.

For your own monitoring, every metric is in Prometheus format: set
`METRICS_PORT` and scrape `/metrics`, or push over OTLP with
`OTEL_METRICS_EXPORTER=otlp`. Import
[`deploy/grafana/arsenal-overview.json`](deploy/grafana/arsenal-overview.json)
into Grafana for a ready-made dashboard. See
[Metrics](docs/operations/metrics.md) for the setup and suggested alerts.

## Run Arsenal on IndentiaDB

For Kubernetes, see the [Arsenal Helm chart](charts/arsenal/README.md) for
both runtime profiles and the embedded IndentiaDB Community Edition setup.

The chart can also configure the instance. With `provisioning.enabled=true` it
creates and updates repositories, Docker ports, groups, permissions, replication
and cleanup policies from your values file, and never deletes. Set
`openshift: true` on OpenShift and OKD. Start from the
[complete example](charts/arsenal/examples/full-provisioned.yaml):

```sh
helm upgrade --install arsenal ./charts/arsenal --namespace arsenal \
  --values charts/arsenal/examples/full-provisioned.yaml
```

The Secrets named in the example must exist first.

The default `arsenal` binary uses **IndentiaDB** for accounts, groups, roles,
permissions, package metadata, search, scan queues and other background jobs.
This is the full API with protocol handlers, SSO and replication. Artifact
bytes stay in the configured filesystem or object store. The registry needs
no separate database server or search service.

Set `ARSENAL_TENANT` to a dedicated installation slug, `INDENTIADB_URL` to the
HTTPS origin and `STORAGE_PATH` to a private absolute directory. Supply
`INDENTIADB_TOKEN`, `JWT_SECRET` and the initial `ADMIN_PASSWORD` as environment
variables from your secret manager, not from a file.

```sh
cargo build --locked --release -p arsenal-backend --bin arsenal
./target/release/arsenal
```

Read the [full registry migration and verification guide](docs/registry-store.md)
before switching an existing installation. IndentiaDB holds accounts, permissions,
background jobs and all other registry records. Arsenal evaluates queries in Rust
on each verified graph revision. It needs no embedded database. The guide covers
export, validation, index rebuilding and cold restart checks.

### Standalone registry

The smaller `arsenal-indentiadb` service offers a generic registry, browser
sessions, search, jobs and supply chain reports. It also runs
inside `arsenal` with `ARSENAL_RUNTIME=indentiadb`. The two APIs use different
account formats and named graphs. Choose one before importing. Switching
modes does not migrate any data. Model payloads can use SeaweedFS.

Build the API with `cargo build --locked --release -p arsenal-indentiadb`.
Use Node.js 22+ for the operator CLI and worker. Set `ARSENAL_TENANT`,
`INDENTIADB_URL` and an absolute `ARSENAL_BLOB_ROOT`. Supply the database
token from your secret manager. For one-time administrator setup, inject a separate
`ARSENAL_ACCOUNT_KEY` containing 32 random bytes encoded as unpadded
base64url. Keep this key out of the API and worker environments.

```sh
node registry/cli.mjs account admin operator
./target/release/arsenal-indentiadb
# In another terminal, with the same tenant and storage
node registry/cli.mjs worker
```

The HTTP service binds to loopback on port 8080. Send a bearer key as
`Authorization: Bearer operator:<key>` or sign in with the account name and
its new key through the same-origin HTTPS login route. The fast search
route and the web client's artifact name search both enforce repository
permissions. The [migration guide](docs/indentiadb.md) covers verified
downloads, account activation, inherited grants, queued scans and rollback.
[Package the Rust runtime](registry/package-native.sh) to deploy the API,
CLI and worker together.

## Model hub, MatrixHub and SeaweedFS

Arsenal can host private models on the native IndentiaDB runtime. Open
**Model hub** at `/admin/models` to import a pinned model
from a MatrixHub or Hugging Face-compatible source, inspect its files and
checksums, and release or revoke a snapshot. Uploaded and replicated versions
start in review. Only an administrator can release them.

- **Hugging Face clients** can create a private model, upload a folder or
  file, browse revisions and download a released snapshot. Set
  `HF_ENDPOINT=https://arsenal.example.org/huggingface/models` for the
  repository named `models`. Inject `HF_TOKEN` from your secret manager.
- **SeaweedFS** stores model bytes through its S3 gateway. Set
  `ARSENAL_MODEL_STORAGE=seaweedfs`, configure the bucket and endpoint, and
  supply tenant credentials from your secret manager. IndentiaDB holds manifests,
  permissions, decisions, report digests and synchronization state.
- **Scheduled replication** imports from an approved HF source or synchronizes
  a dedicated Git branch in either or both directions, including Git LFS.
  Only released content leaves Arsenal. Conflicting edits stop the sync.
- **Fabrica** can read released manifests and attach report digests through
  the API. Arsenal operates independently of Fabrica in this runtime.

See the [model hub guide](docs/model-hub.md) for the upload URL, credentials,
SeaweedFS setup, worker configuration, protocol limits and reproducible
integration checks with real model weights.

## Hub: datasets, viewers, Git, Ollama and imports

The standalone IndentiaDB runtime (`arsenal-indentiadb`) includes a
Hangar-compatible model and dataset hub. Metadata, snapshots, jobs and
community state live in IndentiaDB; blobs, LFS objects, Xet xorbs and imported
files stay in the configured blob store (filesystem or SeaweedFS/S3). See the
[Hub guide](docs/hub.md) for the complete endpoint and environment reference.

### Import models and datasets from S3 or Hugging Face

Open **Import** at `/import` in the web UI (Indentia-UI). Two tabs are
available:

- **S3** — enter an `s3://bucket/prefix` URL, the S3 endpoint, region
  and optional credentials. The viewer lists objects, detects a 40-hex
  revision segment and suggests a namespace and name before importing.
  For example, use the endpoint configured as `S3_ENDPOINT` with
  `s3://model-archives/acme/model/fd9ada7b1790658c30f1b930e5bcff3ca2d0a409/`.

  Access/secret keys are only held in memory for the import job and are never
  written to IndentiaDB or logs. Leave them empty to use the server's
  `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY`; endpoint can also come from
  `S3_ENDPOINT` / `AWS_ENDPOINT_URL`.

- **Hugging Face Viewer** — paste a URL such as
  `https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214` (or a dataset
  URL / `org/name`) to inspect upstream metadata, license, tags and file list,
  then download directly into Arsenal. Private or gated repositories can use
  an HF token in the form or `HF_TOKEN` on the server. `ARSENAL_HUB_UPSTREAM`
  overrides the upstream origin (default `https://huggingface.co`).

Both importers stream files into the blob store, verify sizes and hashes
(SHA-256 for LFS objects, git blob oid for regular files), store large weight
files (`.safetensors`, `.gguf`, `.parquet`, `.bin`, etc. or ≥10 MiB) as LFS
objects, create a released snapshot and materialise the corresponding Git
commit. Progress is tracked in IndentiaDB (`hubImports`) and visible live on
`/import`:

- `POST /api/hub/imports/s3/preview`, `POST /api/hub/imports/s3`
- `POST /api/hub/imports/hf/preview`, `POST /api/hub/imports/hf`
- `GET /api/hub/imports`, `GET /api/hub/imports/{id}`,
  `POST /api/hub/imports/{id}/cancel`

### Import CLI

The `arsenal-indentiadb` binary has an import CLI that talks to a running
server over HTTP. Set `ARSENAL_URL` (default `http://127.0.0.1:8080`) and
`ARSENAL_TOKEN` (`login:key`). For S3, set `S3_ENDPOINT` and use the region
of your bucket. Your secret manager can supply `AWS_ACCESS_KEY_ID` and
`AWS_SECRET_ACCESS_KEY` to the process at startup.

```sh
# Import a model archive from S3-compatible storage
arsenal-indentiadb import s3 \
  --s3-url s3://model-archives/acme/model/fd9ada7b1790658c30f1b930e5bcff3ca2d0a409/ \
  --region us-east-1 \
  --repo acme/model

# Download directly from a Hugging Face URL
arsenal-indentiadb import hf \
  --url https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214 \
  --repo acme/deepseek-v4.1-flash-1214
```

Useful flags: `--bucket`, `--prefix`, `--revision`, `--hf-token`, `--type
model|dataset`, `--visibility public|internal|private`, `--license`, `--task`,
`--library`, `--tags`, `--description`, `--json`, `--no-wait`, `--api-url`,
`--token`. Run `arsenal-indentiadb import s3 --help` or `import hf --help`
(or `arsenal-indentiadb --help`) for the complete usage text. The CLI prints
progress to stderr and exits non-zero when an import fails or is cancelled.

### Datasets, Dataset Viewer and community

- First-class dataset repositories with Hugging Face dataset API under
  `/api/datasets/...`, refs/tree/resolve/preupload/commit, Parquet/Croissant
  endpoints and a built-in **Dataset Viewer**.
- `/datasets-server/...` serves `info`, `splits`, `first-rows`, `rows`,
  `search`, `filter`, `statistics` and `size` for CSV, TSV, JSON, JSONL and
  text datasets. Parquet row statistics/export are currently safe stubs.
- Web pages: `/models`, `/models/:ns/:name`, `/datasets`,
  `/datasets/:ns/:name`, `/discover`, `/collections`,
  `/collections/:owner/:slug`, `/ollama`, `/import` and
  `/admin/access-requests`.
- Community API and UI for collections, likes, gated access requests and
  discussions/pull requests, plus model/dataset metadata editing, safetensors
  and GGUF header viewers, quantization lists and dependency detection.

### Git smart HTTP, git-lfs and Xet uploads

- Clone/push model repositories at `/{ns}/{name}.git` and datasets at
  `/datasets/{ns}/{name}.git` using the system `git` binary (install `git` on
  the runtime host). HTTP Basic auth uses any username and the API key as
  password; public repos allow anonymous clone.
- Git LFS batch/upload/download/verify is supported, with SHA-256 verification
  and per-user object ownership checks at commit time. Lock endpoints return
  404 with `Locking is not supported`.
- Hub API commits are synced into the bare repository and successful pushes to
  `main` are imported back into Hub snapshots (including the Dataset Viewer).
- Xet write-token, xorb and shard upload endpoints under `/xet-cas` validate
  and reassemble uploads into normal SHA-256 LFS objects; Xet downloads are not
  offered.

### Ollama and LM Studio

- Ollama registry endpoints `/v2/{ns}/{name}/manifests/{tag}` and
  `/v2/{ns}/{name}/blobs/{digest}` serve GGUF models with automatic quant
  selection (`latest` prefers `Q4_K_M`; tags match quant groups or file names).
- Private/internal/gated models use Ollama's Ed25519 registry token flow;
  register keys at `/ollama` or `GET/POST /api/v1/me/ollama-keys`.
- `/ollama` also shows `ollama pull <host>/<ns>/<name>:<quant>` commands and
  LM Studio folder-layout download instructions using `HF_ENDPOINT` +
  `hf download`.

## Software supply chain knowledge graph

Arsenal connects an application to its running containers, their immutable image
digests, builds, base images, versioned packages, suppliers, licenses and scan
findings in IndentiaDB. Every answer identifies the inventory revision and
capture time. A tag alone cannot identify the contents of a running container.

| Question | Report | Evidence in the [example inventory](registry/example.json) |
| --- | --- | --- |
| Which production applications are affected by a Log4j vulnerability? | `applications?issue=CVE-2021-44228` | Checkout runs an image containing `log4j-core@2.14.1`. The QA and stopped workloads are excluded. |
| Which container images indirectly contain a component with a forbidden license? | `licenses` | `checkout:1.0` depends on a library that brings in `codec@1.2`, listed under `GPL-3.0-only` in this example policy. |
| Which running workloads use an image that has since been rejected? | `rejected` | The production and QA containers still use the rejected digest. |
| Which builds need to run again after a vulnerability in a base image? | `rebuilds?issue=DEMO-BASE` | Both `runtime/8` and its downstream build `checkout/42` use the affected base, directly or indirectly. |
| Which suppliers introduce the most transitive risks? | `suppliers` | Example has two distinct exposures, Apache one. Two dependency paths to the same Log4j finding count once. |

These are synthetic examples. Reports use the submitted inventory, policy and
findings. A finding under investigation is a potential exposure. The graph
does not determine exploitability or run builds.

### Run the reports

Use Node.js 22+ and a dedicated IndentiaDB instance. Set `ARSENAL_TENANT`
to the installation slug and `INDENTIADB_URL` to the SPARQL origin. Inject
`INDENTIADB_TOKEN` through the secret manager. Give the publisher write access
only to its tenant graphs and use a separate read-only identity for reports.
Run the example in a disposable tenant.

```sh
revision=$(node registry/cli.mjs publish registry/example.json | jq -er .revision)
node registry/cli.mjs report "$revision" applications CVE-2021-44228
node registry/cli.mjs report "$revision" licenses
node registry/cli.mjs report "$revision" rejected
node registry/cli.mjs report "$revision" rebuilds DEMO-BASE
node registry/cli.mjs report "$revision" suppliers
```

Instance administrators can also call
`GET /api/v1/supply-chain/{revision}/{report}` with the report name and optional
issue filter shown above. The server selects the tenant. Repository-scoped
tokens cannot read these cross-repository reports.

## Rust distribution architecture

Arsenal has no relational database or separate search cluster. IndentiaDB
holds every durable registry record, the search data and the supply chain
graph. Artifact bytes stay in a blob store. Model payloads can go to SeaweedFS.

```mermaid
graph LR
    Client["CLI / package manager"]
    Web["Web workspace<br/>Vite · React"]
    Backend["arsenal<br/>Rust · Axum<br/>45+ format handlers"]
    Native["arsenal-indentiadb<br/>generic registry · model hub<br/>(standalone or ARSENAL_RUNTIME=indentiadb)"]
    Ops["registry/cli.mjs<br/>operator CLI · worker"]
    IG[("IndentiaDB<br/>registry revisions · search<br/>supply chain graph")]
    Blob["Blob storage<br/>Filesystem · S3 · Azure · GCS"]
    Seaweed["SeaweedFS<br/>model payloads (S3 gateway)"]
    Scanners["Trivy · Grype · OpenSCAP"]
    Upstream["MatrixHub · Hugging Face · Git LFS"]
    Peer1["Peer instance"]
    Peer2["Peer instance"]

    Client --> Backend
    Web --> Backend
    Web --> Native
    Backend -->|SPARQL query / update| IG
    Native -->|SPARQL query / update| IG
    Ops -->|inventory · reports · jobs| IG
    Backend --> Blob
    Native --> Blob
    Native --> Seaweed
    Ops --> Upstream
    Backend --> Scanners
    Backend <-->|Borg replication| Peer1
    Backend <-->|Borg replication| Peer2
    Peer1 <-->|P2P mesh| Peer2
```

### How the registry persists

The backend's handlers keep issuing parameterized SQL. The Rust store
(`backend/store`) parses it with `sqlparser` and evaluates it in memory
against a projection of the tenant's verified IndentiaDB revisions. A commit
publishes the changed rows as a new revision. See the
[full registry storage guide](docs/registry-store.md).

```mermaid
sequenceDiagram
    participant H as Handler / worker
    participant S as arsenal-store (in process)
    participant G as IndentiaDB (tenant graph)

    H->>S: begin transaction
    S->>G: read head, fetch missing revisions
    S->>S: verify SHA-256 chain, apply to projection
    H->>S: SQL statements (savepoints, rollback)
    S->>S: evaluate against rows, check keys and rules
    H->>S: commit
    S->>G: write blocks, verify digests, stage manifest
    S->>G: conditional update of head (expected previous head)
    G-->>S: new revision or conflict
    S-->>H: success only after publication
```

## Backend Architecture

The backend follows a layered architecture with a middleware pipeline processing every request.

```mermaid
flowchart TD
    REQ["HTTP Request"] --> MW["Middleware Pipeline"]

    subgraph MW["Middleware"]
        direction LR
        CORS["CORS"] --> AUTH["Auth<br/>JWT · OIDC · LDAP<br/>SAML · API Key"]
        AUTH --> RL["Rate Limiter"]
        RL --> TRACE["Tracing<br/>+ Metrics"]
        TRACE --> DEMO["Demo Mode<br/>Guard"]
    end

    MW --> ROUTER["Router<br/>50+ route groups"]

    subgraph HANDLERS["Handler Layer"]
        FMT["Format Handlers<br/>Maven · PyPI · NPM<br/>Docker · 41 more"]
        CORE["Core Handlers<br/>Repos · Artifacts<br/>Users · Auth"]
        ADV["Advanced Handlers<br/>Security · Plugins<br/>Peers · Migration"]
    end

    ROUTER --> HANDLERS

    subgraph SERVICES["Service Layer"]
        direction LR
        ART["Artifact<br/>Service"]
        REPO["Repository<br/>Service"]
        SCAN["Scanner<br/>Service"]
        PLUG["Plugin<br/>Service"]
        SEARCH["Search<br/>Service"]
    end

    HANDLERS --> SERVICES

    subgraph DATA["Data Layer"]
        direction LR
        STORE["arsenal-store<br/>SQL on verified revisions"]
        MS[(IndentiaDB<br/>records · search · graph)]
        FS["Blob storage<br/>FS · S3 · Azure · GCS"]
        SC["Trivy / Grype / OpenSCAP"]
        STORE --> MS
    end

    SERVICES --> DATA
```

## Supported Package Formats

45+ formats organized by ecosystem. Each has a native protocol handler that speaks the package manager's wire protocol.

### Languages & Runtimes

| Format | Aliases | Ecosystem |
|--------|---------|-----------|
| **Maven** | Gradle | Java, Kotlin, Scala |
| **NPM** | Yarn, Bower, pnpm | JavaScript, TypeScript |
| **PyPI** | Poetry, Conda, JupyterLab Extensions | Python |
| **NuGet** | Chocolatey, PowerShell | .NET, C# |
| **Cargo** | | Rust |
| **Go** | | Go modules |
| **RubyGems** | | Ruby |
| **Hex** | | Elixir, Erlang |
| **Composer** | | PHP |
| **Pub** | | Dart, Flutter |
| **CocoaPods** | | iOS, macOS |
| **Swift** | | Swift Package Manager |
| **CRAN** | | R |
| **SBT** | Ivy | Scala, Java |

### Containers & Infrastructure

| Format | Aliases | Ecosystem |
|--------|---------|-----------|
| **Docker / OCI** | Podman, Buildx, ORAS, WASM OCI, Helm OCI | Container images |
| **Helm** | | Kubernetes charts |
| **Terraform** | OpenTofu | Infrastructure modules |
| **Vagrant** | | VM boxes |

### System Packages

| Format | Ecosystem |
|--------|-----------|
| **RPM** | RHEL, Fedora, CentOS |
| **Debian** | Ubuntu, Debian |
| **Alpine** | Alpine Linux (APK) |
| **Pacman** | Arch Linux (hosted) |
| **Conda** | Conda channels |
| **OPKG** | OpenWrt, embedded Linux |

### Configuration Management

| Format | Ecosystem |
|--------|-----------|
| **Chef** | Chef Supermarket |
| **Puppet** | Puppet Forge |
| **Ansible** | Ansible Galaxy |

### ML / AI

| Format | Ecosystem |
|--------|-----------|
| **HuggingFace** | Hub models (proxy and hosted; not datasets or Spaces) |
| **ML Model** | Generic ML artifacts |
| **MCP Registry** | Model Context Protocol server catalog (server.json, registry API v0.1; hosted) |

### Editor Extensions

| Format | Aliases | Ecosystem |
|--------|---------|-----------|
| **VS Code** | | Extension marketplace (VS Code, Cursor, Windsurf, Kiro) |
| **JetBrains** | | Plugin repository |

### Schemas

| Format | Ecosystem |
|--------|-----------|
| **Protobuf / BSR** | Buf Schema Registry, Connect RPC |

### Other

| Format | Ecosystem |
|--------|-----------|
| **Conan** | C, C++ |
| **Git LFS** | Large file storage |
| **Bazel** | Bazel modules |
| **P2** | Eclipse plugins |
| **Generic** | Any file type |

> Custom formats can be added via the [WASM plugin system](#wasm-plugin-system).

## Security Scanning Pipeline

Every artifact upload is automatically scanned for known vulnerabilities.

```mermaid
flowchart LR
    UP["Artifact<br/>Upload"] --> HASH{"SHA-256<br/>Dedup"}
    HASH -->|New artifact| T["Trivy<br/>FS Scanner"]
    HASH -->|New artifact| G["Grype<br/>Dependency Scanner"]
    HASH -->|Already scanned| CACHE["Cached<br/>Results"]
    T --> SCORE["Vulnerability<br/>Score A-F"]
    G --> SCORE
    CACHE --> SCORE
    SCORE --> POL{"Policy<br/>Engine"}
    POL -->|Pass| OK["Stored"]
    POL -->|Fail| Q["Quarantined"]
```

- **Dual scanner** - Trivy for filesystem/container analysis, Grype for dependency trees
- **Scoring** - A through F grades based on finding severity and count
- **Policies** - Configurable rules that block or quarantine artifacts
- **Signing** - GPG/RSA signing for Debian, RPM, Alpine, Pacman, and Conda packages

> **Container-image scanning (`TRIVY_ADAPTER_URL`).** The base `docker-compose.yml`
> wires `TRIVY_URL` for the legacy trivy *server* (filesystem / incus rootfs
> scanning) only. To get first-class Trivy container-*image* reports, set
> `TRIVY_ADAPTER_URL` (e.g. `http://scanner-adapter:8080`) so the backend
> registers the dedicated `ImageScanner` against the in-repo
> [`scanner-adapter`](docker/scanner-adapter/README.md) (Harbor Pluggable Scanner
> API). Without it, images are still covered by grype (registry mode) but no
> Trivy image report is produced. Uncomment the `TRIVY_ADAPTER_URL` line and the
> `scanner-adapter` service in `docker-compose.yml` to enable it.
>
> Incus/LXC image scanning is enabled by default whenever either Trivy URL is
> configured. Set `INCUS_SCANNER_ENABLED=false` to leave that scanner out of the
> scanner registry when the deployment does not accept Incus images. This does
> not disable Trivy filesystem or container-image scanning.
>
> The adapter pulls images back from the registry, so it must be told an
> address of the backend that is reachable *from the adapter container* —
> `localhost` is not, since the adapter itself listens on `:8080` in its own
> network namespace (#3169). When nothing is configured the backend now
> advertises its own container address automatically; set
> `TRIVY_ADAPTER_REGISTRY_URL` (or the shared `AK_GRYPE_REGISTRY_HOST`) to
> override, e.g. `http://backend:8080`. The automatic derivation is skipped
> when the adapter's own URL is a loopback address, because that normally means
> the adapter shares this network namespace (`cargo run` next to a local
> adapter, or `network_mode: host`). It is **not** skipped correctly for an
> adapter container published on loopback (`docker run -p 127.0.0.1:8081:8080
> …scanner-adapter`): there the backend reaches the adapter over loopback but
> the adapter cannot reach the backend that way, so set
> `TRIVY_ADAPTER_REGISTRY_URL` explicitly. The backend logs which fallback it
> took on every scan. Give the adapter its **own** trivy
> cache volume — reusing the trivy server's root-owned `trivy_cache` fails
> with `permission denied` on `fanal/fanal.db` because the adapter runs
> unprivileged (UID 1001).
>
> **Not-applicable scanners.** A scanner that does not apply to an artifact's
> format (e.g. the filesystem/incus/openscap scanners on a Docker image) records
> a `not_applicable` result — a benign terminal state, distinct from `failed`.
> The scan-list API folds multiple `not_applicable` results for the same
> artifact into a single summary row (`collapsed_not_applicable_count` +
> `collapsed_scan_types`) so they read as one muted "not applicable" indication
> rather than N failures.

## Borg Replication

**With fallback configured, clients can pull a new release from their local
Arsenal before replication finishes.** If the pull leaves a usable copy in
the local proxy cache, Arsenal can verify and store those bytes locally when
the replication job arrives.
The same image layer or package file can cross the site link just once.

Each site runs a full Arsenal instance with its own IndentiaDB and artifact
storage. You choose which repositories to replicate and in which direction.
A successful publish means the source accepted the upload. Delivery to other
sites happens asynchronously.

### When a deployment beats replication

A CI job at site A publishes `docker-hosted/team/api:git-7c19a2f`. Seconds
later, Argo CD starts a rollout at site B. The Kubernetes node pulls from B,
even though B does not yet have the image in its hosted repository.

```mermaid
sequenceDiagram
    participant CI as CI at A
    participant A as Arsenal A
    participant B as Arsenal B
    participant K as Kubernetes at B
    CI->>A: Publish image
    A->>A: Queue replication to B
    K->>B: Pull from the local registry
    B->>A: Fetch missing manifest and blobs via the configured proxy
    A-->>B: Return image data
    B-->>K: Serve the pull and cache eligible content
    A->>B: Check each blob by digest
    B->>B: Verify cached bytes and save a hosted copy
    B-->>A: Confirm the verified digest
    A->>B: Send remaining blobs, then the manifest
    K->>B: Pull the same digest again
    B-->>K: Serve from hosted storage
```

Suppose the image has a **600 MiB base layer** and a **20 MiB application
layer**. If only the base layer is still in B's proxy cache, B can verify
and reuse it. A sends just **20 MiB of layer data** during replication, plus
the manifest, any missing configuration and control messages. If both layers
qualify, A sends **zero layer bytes**. Once B has committed the image,
it can serve that digest even if the proxy cache is cleared or A goes offline.

### Configure the two directions of traffic

**A pushes to B in the background. B reads from A on a local miss.** Configure
these separately. A client pull uses the normal registry or package URL at B.
It does not create a replication subscription.

1. **Prepare both sites.** Use the full Arsenal runtime on both sites. Create
   a hosted repository with the same key and format on each. Use a distinct
   `PEER_INSTANCE_NAME` and a reachable `PEER_PUBLIC_ENDPOINT` per site.
   Configure a stable `PEER_API_KEY` through your secret manager.
2. **At A, subscribe B.** Open **Administration → Monitoring → Transfers →
   Servers and replication subscriptions**. Register B with its HTTPS endpoint
   and a credential accepted by B. Select A's hosted repository, choose a mode
   below and click **Save subscription**. Use **Queue missing files** for
   existing content. Review filters and available storage before a large sync.
3. **At B, configure the read path.** Create a remote repository backed by A
   with read-only upstream access. Choose the routing below for each format.
   Replication always writes to B's hosted repository.
4. **Grant access at B.** The trusted replication identity needs write access
   to the hosted destination and read access to the remote for cache reuse,
   including `write:artifacts` and `read:artifacts`. Propagating deletions
   also requires `delete:artifacts` and repository delete permission. A
   successful upload alone does not prove that deletions will propagate.
   For package reuse, B must recognize the replication identity as an admin.
   Scope its token to the required repositories and actions.

| Subscription at A | API mode | What happens |
| --- | --- | --- |
| New uploads | `push` | Queue matching new uploads as they arrive. This is the default. |
| Uploads and scheduled catch-up | `mirror` | Queue new uploads and check for missed content on a UTC cron schedule. |
| Off | `none` | Keep the assignment with replication disabled. |

The subscription API rejects `pull`. The read path below works independently
of these modes. To publish from multiple sites, choose an authoritative writer
for each repository and configure each required direction explicitly.

<details>
<summary>Configure a subscription through the API</summary>

On A, register B with `POST /api/v1/peers` using `name`, `endpoint_url`
and `api_key`. Use the returned peer ID and the UUID of A's hosted repository.
This example uses an admin token for A and schedules catch-up every six hours
in UTC. The first pass can run immediately. Review the repository size first.

```bash
curl --fail-with-body -X POST "$SITE_A/api/v1/peers/$PEER_ID/repositories" \
  -H "Authorization: Bearer $TOKEN_A" \
  -H "Content-Type: application/json" \
  -d "{\"repository_id\":\"$REPO_ID\",\"replication_mode\":\"mirror\",\"replication_schedule\":\"0 */6 * * *\"}"
```

An optional `replication_filter` accepts `include_patterns` and
`exclude_patterns`. The worker matches these against `name:version` or
the name alone when there is no version. Exclusions take precedence.
To queue a pass manually, call
`POST /api/v1/peers/{peer_id}/repositories/{repository_id}/sync` on A.

</details>

#### Docker and OCI images

At B, point a remote Docker repository named `site-a-proxy` at A's registry
origin. Set the fallback on B's `docker-hosted` repository. For example, with
path-based routing and no separate connector host, use
`PUT /artifactory/api/repositories/docker-hosted/docker-routing` with this body.

```json
{"usePath":true,"connectorHost":null,"fallback":"site-a-proxy/docker-hosted"}
```

Clients keep pulling `registry-b.example.org/docker-hosted/team/api:git-7c19a2f`.
They must authenticate and have read access to both repositories at B. Keep
fallback one-way and preserve `X-Arsenal-Registry-Hop` through reverse proxies.
**Deploy by digest or unique tag.** An existing local `latest` can still point
to an older image during replication. A local deletion takes precedence over
fallback. Keep required signatures available at B.

#### Ordinary package files

At B, create a virtual repository such as `releases-all`. Put the local
`releases` repository first and a remote proxy for A's `releases` second.
Point package clients at `releases-all`. For example, a request for
`tools/agent-2.4.zip` can reach A through the proxy while the local file is
pending. The replication job later writes to `releases`.

Arsenal looks for a fresh file of the same format at the exact same path in
the remote cache. A verified hit can supply a small upload or fill a large
upload in chunks. Arsenal still finalizes the upload and its package metadata.
A complete cache hit can reduce the file payload sent by replication to **zero
bytes**. Formats that cache a download under a different path use the normal
transfer.

### What happens if a check fails?

Both peers must support reuse. B checks permissions and applicable origin,
quarantine and scan policies, then verifies the actual bytes against the
expected size and SHA-256. A matching filename or cache record alone is
insufficient. Allow space for staging and a separate hosted copy.

| Situation | Result |
| --- | --- |
| B already holds the OCI blob at the expected size | A skips that blob. |
| A cached copy has expired, is missing or fails verification | A sends the required bytes normally. An interrupted OCI transfer can resume from its saved offset. |
| B cannot read the remote cache with the replication credential | Replication uses the ordinary upload path, subject to the destination's write policy. |
| The link fails before B has the requested content | A local miss may fail. Completed hosted copies remain available. |

### Verify delivery

Use a test repository and a new digest or version. Pull through B before
delivery, then inspect **Transfers** at A for the peer, path, status and
bytes sent. After completion, disable fallback on the test repository or
read directly from B's hosted package repository. Pull from a clean client
and compare the image digest or file SHA-256 with A. This distinguishes a
successful early download from a durable replica.

See [routing, cache eligibility and recovery](docs/registry-reliability.md)
for detailed checks. For multiple servers sharing a single database and
storage backend, see [active nodes](docs/registry-ha.md).

## WASM Plugin System

Extend Arsenal with custom format handlers compiled to WebAssembly.

- **WIT-based interface** - Plugins implement a well-defined `FormatHandler` contract
- **Wasmtime runtime** - Sandboxed execution with fuel-based CPU limits and memory caps
- **Hot reload** - Install, enable, disable, and reload plugins without restart
- **Sources** - Load from Git repositories or ZIP uploads

## Rust distribution quick start

```bash
git clone https://github.com/IndentiaPlatform/arsenal
cd arsenal
docker compose up -d
```

[`docker-compose.yml`](docker-compose.yml) starts:

| Service | What it runs |
| --- | --- |
| `indentiadb` | IndentiaDB (`ghcr.io/indentiaplatform/indentiadb`, pinned by commit; override with `INDENTIADB_IMAGE`) |
| `backend` | The `arsenal` API, sharing IndentiaDB's network namespace so it reaches the database over loopback |
| `trivy`, `openscap` | Vulnerability and compliance scanners |
| `web` | Caddy serving the web UI and routing the API and package formats to the backend, on ports 30080 and 30443 |
| `secrets-init`, `scan-workspace-init` | One-shot setup: generated secrets and volume ownership |

The initial admin password is in the backend's storage volume:
`docker compose exec backend head -n1 /data/storage/admin.password`. Set
`ADMIN_PASSWORD` before the first start to choose it yourself. Dependency-Track
is optional: `docker compose --profile dtrack up -d` with
`DEPENDENCY_TRACK_ENABLED=true`.

The `backend`, `openscap` and `web` images are built from the checkout when
the tag in `ARSENAL_VERSION` (default `latest`) is not available. To install
without cloning, run the [quickstart installer](scripts/install.sh):
`curl -fsSL https://raw.githubusercontent.com/IndentiaPlatform/arsenal/main/scripts/install.sh | bash`.

Before production:

- Run IndentiaDB as a managed cluster rather than the single bundled container.
  Set `INDENTIADB_URL` (HTTPS), `ARSENAL_TENANT` and `INDENTIADB_TOKEN`, remove
  the `indentiadb` service and the backend's `network_mode`, and give the
  backend its own network alias `backend`.
- Set `SITE_ADDRESS` and `AK_EXTERNAL_URL` to your domain so Caddy obtains a
  certificate.
- Supply `JWT_SECRET`, `AK_WEBHOOK_SECRET_KEY` and `ADMIN_PASSWORD` from your
  secret manager instead of the generated files, and back up the volumes.

## Documentation

Read the [English documentation](https://arsenal.indentia.ai/docs/) or the [Nederlandse documentatie](https://arsenal.indentia.ai/nl/docs/).

The documentation lives in [`docs/`](docs/) in this repository, next to the code
it describes:

- **[Compatibility surfaces and vendor identifiers](docs/compatibility.md)** — Why Artifactory/Xray/Nexus/Harbor-shaped endpoints and headers exist, and how the trademark and attribution notices relate to them
- **[Metrics](docs/operations/metrics.md)** — The built-in dashboard, scraping `/metrics` with Prometheus, OTLP push, the Grafana dashboard and suggested alerts
- **[Cross-site replication](#borg-replication)** — Configure early pulls, reuse cached layers and package files, and verify independent hosted copies
- **[Air-gapped deployments](docs/air-gapped.md)** — Seed-then-disconnect, low-side/high-side peer replication, offline Remote and scanner settings, the background jobs that reach out, and a verification checklist
- **[Proxy cache freshness](docs/proxy-cache-freshness.md)** — How mutable metadata and immutable artifacts expire on different schedules, and why an upstream yank surfaces as a resolution failure while the artifact still serves
- **[Chunked uploads](docs/chunked-uploads.md)** — Resumable upload sessions for large artifacts
- **[Configuration as code](docs/config-as-code.md)** — Declaring repositories and settings instead of clicking them
- **[Audit events](docs/audit-events.md)** — What is recorded, and how to read it back
- **[Test plan](docs/TEST_PLAN.md)** — How to verify an installation end to end
- **[mise / aqua GitHub-Releases proxy](docs/mise-aqua.md)** — Mirror GitHub release assets using the github, mise or aqua format with finite caching
- **[MCP registry](docs/mcp-registry.md)** — Host an MCP server catalog for VS Code, Copilot and `mcp-publisher`; every package a server runs resolves to an Arsenal repository and is gated like any other artifact
- **[Hugging Face proxy](docs/huggingface.md)** — Proxy and cache huggingface.co for `huggingface_hub` / `hf download` via `HF_ENDPOINT`
- **[Hub: datasets, viewers, Git, Ollama and imports](docs/hub.md)** — Hangar-compatible Hub layer on IndentiaDB, Dataset Viewer, Git smart HTTP/LFS, Xet uploads, Ollama/LM Studio, S3 and Hugging Face URL imports, CLI and Indentia-UI pages
- **[Bazel module registries](docs/bazel.md)** — `--registry=` setup, and how a hosted module name hides the upstream versions in a virtual repository

## Project Structure

```
arsenal/
├── backend/          # Rust backend (Axum, IndentiaDB)
│   ├── src/
│   │   ├── api/      # Handlers, middleware, routes
│   │   ├── formats/  # 45+ format handler implementations
│   │   ├── services/ # Business logic
│   │   ├── models/   # Data models
│   │   └── storage/  # Filesystem, S3, Azure and GCS blob backends
│   ├── store/        # SQL evaluation on verified IndentiaDB revisions
│   ├── store-derive/ # Query and row macros for the store
│   └── indentiadb/   # Standalone registry, sessions, search and model hub
├── registry/         # Operator CLI, worker, supply chain publisher and reports
├── web/              # Web workspace (Vite, React, @indentia/ui)
├── scripts/          # Test runners, native client tests, stress tests
└── .github/          # CI/CD workflows
```

## Technology Choices

| Layer | Choice | Why |
|-------|--------|-----|
| Backend language | **Rust** | Memory safety, performance, strong type system |
| Web framework | **Axum** | Tower middleware ecosystem, async-first |
| Database | **IndentiaDB** | Tenant-scoped registry revisions and coordination |
| Query evaluation | **arsenal-store** (`sqlparser`) | Existing SQL runs in process on verified revisions, no database server |
| Search | **IndentiaDB** | Quick search and SPARQL reports, no separate search cluster |
| Security scanning | **Trivy + Grype + OpenSCAP** | Complementary coverage, industry standard |
| Plugin runtime | **Wasmtime** | Sandboxed, portable, WIT contract system |
| Storage | **Filesystem / S3 / Azure / GCS** | Simple default, cloud-ready upgrade path |
| Model payloads | **SeaweedFS** (optional) | S3-compatible store for large model files |

## CI/CD Pipeline

Seven GitHub Actions workflows handle testing, publishing, and deployment.

```mermaid
flowchart TD
    subgraph TRIGGER["Triggers"]
        PUSH["Push / PR<br/>to main"]
        TAG["Tag v*"]
        CRON["Daily 2 AM UTC"]
        SITE_PUSH["Push to site/**"]
    end

    subgraph CI["ci.yml — Every Push/PR"]
        direction TB
        LINT["🦀 Lint Rust<br/>fmt + clippy"]
        UNIT["🧪 Unit Tests<br/>cargo test --lib"]
        INTEG["🔗 Integration Tests<br/>+ IndentiaDB<br/>(main push only)"]
        SMOKE["🔥 Smoke E2E<br/>PyPI · npm · Cargo<br/>docker-compose.test.yml"]
        AUDIT["🔒 Security Audit<br/>cargo audit"]
        CI_OK["✅ CI Complete"]

        LINT --> UNIT
        LINT --> INTEG
        UNIT --> SMOKE
        SMOKE --> CI_OK
        AUDIT --> CI_OK
    end

    subgraph DOCKER["docker-publish.yml — Push to main / tags"]
        direction TB
        BE_BUILD["Backend<br/>amd64 + arm64"]
        OS_BUILD["OpenSCAP<br/>amd64 + arm64"]
        BE_MERGE["Multi-Arch<br/>Manifest"]
        OS_MERGE["Multi-Arch<br/>Manifest"]

        BE_BUILD --> BE_MERGE
        OS_BUILD --> OS_MERGE
    end

    subgraph E2E["e2e.yml — Manual / called by release"]
        direction TB
        PKI["🔐 Setup PKI<br/>TLS + GPG"]
        NATIVE["📦 Native Client Tests<br/>10 formats"]
        STRESS["🔥 Stress Tests<br/>100 concurrent uploads"]
        FAILURE["💥 Failure Tests<br/>crash · db · storage"]

        PKI --> NATIVE
        NATIVE --> STRESS
        NATIVE --> FAILURE
    end

    subgraph RELEASE["release.yml — Tags v*"]
        direction TB
        E2E_GATE["🚦 E2E Gate<br/>all formats + stress + failure"]
        BINARIES["📦 Build Binaries<br/>linux + macOS<br/>amd64 + arm64"]
        GH_RELEASE["🚀 GitHub Release<br/>binaries + checksums"]

        E2E_GATE --> BINARIES
        BINARIES --> GH_RELEASE
    end

    subgraph NIGHTLY["scheduled-tests.yml — Daily"]
        direction TB
        NIGHTLY_E2E["🌙 Nightly Smoke E2E"]
        DEP_CHECK["🔍 Dependency Check"]
        SEC_SCAN["🔒 Security Scan"]
    end

    subgraph SITE["site.yml"]
        PAGES["📄 Build + Deploy<br/>GitHub Pages"]
    end

    subgraph AMI["ami-build.yml"]
        PACKER["🖥️ Packer Build AMI"]
    end

    PUSH --> CI
    PUSH --> DOCKER
    TAG --> RELEASE
    TAG --> DOCKER
    CRON --> NIGHTLY
    SITE_PUSH --> SITE
    GH_RELEASE -.->|"on release published"| AMI

    classDef trigger fill:#6f42c1,color:#fff,stroke:#6f42c1
    classDef ci fill:#2ea44f,color:#fff,stroke:#2ea44f
    classDef docker fill:#0969da,color:#fff,stroke:#0969da
    classDef release fill:#d97706,color:#fff,stroke:#d97706

    class PUSH,TAG,CRON,SITE_PUSH trigger
    class LINT,UNIT,INTEG,SMOKE,AUDIT,CI_OK ci
    class BE_BUILD,OS_BUILD,BE_MERGE,OS_MERGE docker
    class E2E_GATE,BINARIES,GH_RELEASE release
```

| Workflow | Trigger | What It Does |
|----------|---------|--------------|
| **ci.yml** | Every push/PR | Lint, unit tests, integration tests, smoke E2E (PyPI, npm, Cargo) |
| **docker-publish.yml** | Push to main, tags | Multi-arch Docker images (backend + OpenSCAP) to ghcr.io |
| **e2e.yml** | Manual or called by release | Full E2E: 10 native client formats, stress, failure injection |
| **release.yml** | Tags `v*` | E2E gate, cross-platform binaries, GitHub Release |
| **scheduled-tests.yml** | Daily 2 AM UTC | Nightly smoke E2E, dependency check, security scan |
| **site.yml** | Push to `site/**` | Build and deploy docs to GitHub Pages |
| **ami-build.yml** | On release published | Bake AWS AMI with Packer |

## Contributing

We welcome contributions! See [CONTRIBUTING.md](CONTRIBUTING.md) for guidelines.

Have questions or ideas? Open an issue in [this repository](https://github.com/IndentiaPlatform/arsenal/issues).

## License

Apache License 2.0 — see [LICENSE](LICENSE) for details. Portions derived from Artifact Keeper remain
under the MIT License; the retained upstream text is in [LICENSE-MIT](LICENSE-MIT). See
[NOTICE](NOTICE) and [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES) for full provenance and third-party
attributions.

The Apache License 2.0 applies only to the source code in this repository. External container images
referenced by `docker-compose.yml` — including `ghcr.io/indentiaplatform/indentiadb` and
other IndentiaDB builds — are distributed under their own terms and are not licensed under
Apache-2.0.

---

Built with Rust.

"JFrog", "Artifactory" and "Xray" are trademarks of JFrog Ltd. "Sonatype" and "Nexus" are trademarks
of Sonatype, Inc. "Red Hat" and "Quay" are trademarks of Red Hat, Inc. "Harbor" and "MatrixHub" refer to
the CNCF projects of those names. Arsenal is not affiliated with, endorsed by, or supported by any of these
projects or vendors; product names are used solely to describe interoperability.
