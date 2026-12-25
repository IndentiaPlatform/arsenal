# Arsenal Helm chart

This chart deploys the combined Arsenal API image and the web image in one
Deployment. Caddy serves the web app and proxies requests to the API in the
same Pod. It supports the `full` compatibility runtime and the
`indentiadb` native runtime.

The chart needs Kubernetes 1.29 or newer. Use an external IndentiaDB for
production. The embedded IndentiaDB Community Edition profile is for local
evaluation on a cluster that enforces Kubernetes NetworkPolicies.

## Runtime profiles

| `runtime` | Components | Required credentials |
| --- | --- | --- |
| `full` | Arsenal compatibility API and Caddy web proxy | IndentiaDB token and `JWT_SECRET` |
| `indentiadb` | Native API, Caddy web proxy and registry worker | IndentiaDB token and an account key when bootstrapping the first administrator |

The API, proxy and worker share a Pod. This lets Caddy reach the native API on
loopback and lets the native worker use the API's blob volume. Both run as UID
1001 so the worker can read the API's private files. The default single replica
is replaced on upgrade. The full runtime also supports active replicas sharing
external IndentiaDB and a ReadWriteMany volume. See [multi-node operation](../../docs/registry-ha.md)
and [example values](examples/multi-node.yaml) before scaling up.

Install a separate release and follow the [migration guide](../../docs/indentiadb.md)
to move between runtimes. The chart rejects an in-place runtime switch. Back up
the IndentiaDB graphs and Arsenal data together. See the
[storage guide](../../web/src/docs/content/en/operations/storage-and-backup.md).

## External IndentiaDB

Copy [the full example](examples/full.yaml) or [the native example](examples/native.yaml)
to a local values file and set your database URL, tenant and Ingress host.
Create the namespace and referenced Secrets through your deployment tooling.
Set the backend, web and worker image tags to the same Arsenal release or
commit. The web image must include this chart's Caddy configuration.

```sh
kubectl create namespace arsenal
helm install arsenal ./charts/arsenal --namespace arsenal --values ./arsenal-values.yaml --wait
```

For `full`, set a stable `JWT_SECRET` in the backend Secret. You can also
inject `ADMIN_PASSWORD` through `backend.secretEnv` for a new installation.

For a new native tenant, enable account bootstrap and set
`ARSENAL_ACCOUNT_KEY` in its Secret to at least 32 random bytes encoded as
unpadded base64url. The init container creates the first administrator before
readiness checks begin. It skips creation when that login already exists.
After setup, run a Helm upgrade with `accountBootstrap.enabled=false` before
removing the bootstrap Secret. Keep the key for signing in until you rotate it.

The worker runs `node registry/cli.mjs worker`. It processes registry jobs and
must remain enabled for those jobs to complete. Set `worker.enabled=false`
only when a separate worker is running against the same tenant and blob store.
Set `native.catalog` when pointing a native installation at an imported
catalog. The chart sends that revision to both API and worker.
The stock worker image does not include Trivy or its offline vulnerability
database. To process imported offline scan jobs, use a worker image with Trivy,
populate its cache and set `ARSENAL_TRIVY_BIN` and `ARSENAL_TRIVY_CACHE` through
`worker.extraEnv`.

## Local Community Edition database

Use [the embedded example](examples/native-embedded.yaml). The API reaches the
embedded IndentiaDB Community Edition database on loopback. The chart applies a NetworkPolicy to allow only Caddy's
port from other Pods. Create the password and account key Secrets first.

```sh
kubectl create namespace arsenal
kubectl -n arsenal create secret generic arsenal-embedded-database \
  --from-literal=SURREAL_PASS='<private-password>'
kubectl -n arsenal create secret generic arsenal-admin \
  --from-literal=ARSENAL_ACCOUNT_KEY='<43-character-base64url-key>'

helm install arsenal ./charts/arsenal \
  --namespace arsenal \
  --values charts/arsenal/examples/native-embedded.yaml \
  --wait
```

The embedded database and Arsenal files use separate persistent volumes. Set
`persistence.enabled=false` and
`database.embedded.persistence.enabled=false` only for disposable tests.
Helm deletes chart-managed claims on uninstall. Use existing claims if you
need volume lifecycles independent of the Helm release.

## Storage, ingress and configuration

The main volume is mounted at `/data`; the native blob root is `/data/modelhub`.
The full runtime also stores artifacts, backups and plugins below `/data`.
Set `backend.storageBackend` to `s3`, `gcs` or `azure` for full runtime
object storage. Configure the provider through the backend environment and keep
the volume for other persistent files. Set the native API's
`ARSENAL_MODEL_STORAGE` and SeaweedFS settings through the backend environment
when using [external model storage](../../docs/model-hub.md#seaweedfs-for-model-bytes).

The Ingress sends traffic to Caddy over HTTP inside the cluster. With Ingress
TLS enabled, provide the referenced TLS Secret and use the HTTPS Ingress host.
For TLS at an external gateway, set `arsenal.externalUrl` to the public HTTPS
origin. Native browser sessions use secure cookies. For a plain HTTP
port-forward, use the API with a bearer account.

Use `backend.extraEnv` and `backend.secretEnv` for compatibility-runtime
integrations and native API settings. The corresponding worker values are
`worker.extraEnv` and `worker.secretEnv`. Secret references use this shape:

```yaml
backend:
  secretEnv:
    ARSENAL_MODEL_TOKEN_MATRIX:
      name: arsenal-model-source
      key: token
```

Configure compatibility scanners and Dependency-Track as external services
through the backend environment. Set `TRIVY_ADAPTER_REGISTRY_URL` to the
Arsenal origin that the scanner adapter can reach. Air-gapped installations
should mirror and pin all images,
including the Node.js worker image and the optional embedded IndentiaDB
Community Edition image.

The backend's default memory limit is 2 GiB. A registry with many artifacts
needs more: set `backend.resources` from what the instance really uses.

## OpenShift

Set `openshift: true` to leave out the fixed UID, GID and fsGroup, so the
`restricted-v2` SCC can assign its own. The containers keep their dropped
capabilities and `allowPrivilegeEscalation: false`.

## Docker connector ports

`dockerConnectors` gives a local or virtual docker repository its own port, as
Nexus does. The chart adds the ports to the Service, and the provisioning Job
sets them on the repositories:

```yaml
dockerConnectors:
  - {repository: docker-hosted, port: 5000, forceBasicAuth: true}
  - {repository: docker-group, port: 8082, forceBasicAuth: true}
```

The connectors speak plain HTTP inside the cluster. Terminate TLS in front of
them. Remote repositories are refused: put them in a virtual repository.

## Configuration from the values

With `provisioning.enabled=true` a post-install and post-upgrade hook Job
configures the instance through its API. Argo CD runs it as a PostSync hook.
[The provisioned example](examples/full-provisioned.yaml) shows every section.
It needs the `full` runtime.

| Value | Configures |
| --- | --- |
| `repositories`, or `existingConfigMap` with a whole export under `config.json` | Repositories, as in [configuration as code](../../docs/config-as-code.md) |
| `secrets` | The Kubernetes Secret behind each `secret_ref` in the repositories |
| `groups`, `permissions` | Groups and their rights on a repository |
| `peers`, `syncPolicies` | Replication to other instances |
| `lifecyclePolicies` | Cleanup policies |

What to know before you use it:

- It creates and updates. It never deletes, so remove a setting on the instance
  as well as from the values.
- A failed Job fails the Helm upgrade. The Job stays, so its log can be read.
- `provisioning.dryRun=true` logs what would change and writes nothing. It fails
  when a setting refers to a repository that does not exist yet.
- Use `auth.tokenSecret` with an admin API token once the instance runs. A
  password login counts toward the limit of 10 logins per user and address in 15
  minutes. The Job waits when it hits that limit, which can outlast
  `helm --timeout`.
- A changed upstream password alone is not noticed, because the API never
  returns the stored one. Change another field of that repository too, or set
  the password through the API.
- An existing peer's API key is not updated either. Delete the peer first.
- Scan policies, curation rules, quality gates, users and SSO are not covered.
  SSO and other instance settings go through `backend.extraEnv` and
  `backend.secretEnv`.
