# Active Arsenal nodes and read-only maintenance

[Nederlandse instructies](#meerdere-actieve-nodes-en-onderhoud)

## One registry, multiple active nodes

Run two or more **full** Arsenal processes behind a load balancer that checks
`/readyz`. Each can serve reads and accept writes. They share a single logical
registry. Separate sites with their own databases use replication and have a
different failure model. Availability of IndentiaDB, shared storage, the load
balancer and identity provider remains the operator's responsibility.

1. Back up the database and storage together. Bring up one node and finish
   administrator bootstrap before scaling an existing installation.
2. Set `ARSENAL_RUNTIME=full` and `ARSENAL_MULTI_NODE=true` on **every** active
   node. Use the same Arsenal release, `INDENTIADB_URL`, `ARSENAL_TENANT`,
   public URL, JWT signing key, encryption keys and authentication configuration.
   Inject credentials through your secret manager. Keep clocks synchronized.
3. Give every node access to the same storage namespace. A filesystem deployment
   needs a shared read/write mount at identical paths. For S3, use the same
   bucket and prefix and share upload staging and backup paths too.
4. Route traffic to ready nodes. Test a publication on each node, download from
   its peer, then drain one node. Retry interrupted transfers. Keep requests in
   a single upload or sign-in flow on the same node when using local session
   state. Check database and storage availability before returning a node.

The [Helm example](../charts/arsenal/examples/multi-node.yaml) assumes existing
Secret objects and a shared claim. Adapt the endpoint, references and storage
class to your installation. With `replicaCount > 1` the chart requires an external
database, the full runtime and `ReadWriteMany` persistence, enables coordination,
sets a rolling update with zero planned unavailable replicas and limits voluntary
disruptions to one at a time. Check that the existing volume actually supports
concurrent mounts. The chart cannot verify an external volume's capabilities.
Render locally before changing any deployment.

```sh
helm lint charts/arsenal -f charts/arsenal/examples/multi-node.yaml
helm template arsenal charts/arsenal -f charts/arsenal/examples/multi-node.yaml
```

Writers acquire a tenant-wide lease before starting a transaction. The database
checks the graph revision again on commit. This serializes commits across nodes,
so extra nodes improve availability and read capacity. The lease renews every
15 seconds and expires after 60 seconds without renewal. After an abrupt failure,
writes may time out until expiry. Retry with backoff and check the published digest
before resending a write. Schedulers use shared job leases and claim tokens.
To return to one node, drain the others first, retain the shared database and
storage and set the replica count back to one.

## Read-only maintenance

In **Settings → Registry write access** (`/admin/settings`), sign in as an
instance administrator and confirm **Enable read-only mode**. The card refreshes
every 30 seconds. **Resume writes** reopens the registry. A read-only registry
still accepts sign-in, downloads of existing content and search. Session state,
access records, metrics and audit events can still change. A request to a proxy
repository can fetch upstream content and populate its internal cache. New
uploads, deletes and configuration changes receive HTTP 403. OCI clients receive
`DENIED`. Unavailability of the mode check prevents writes.

Use the authenticated admin endpoint to check each node directly.

| Method and path | JSON body | Effect |
| --- | --- | --- |
| `GET /api/v1/admin/registry-mode` | — | Returns `read_only` and `multi_node` booleans |
| `PUT /api/v1/admin/registry-mode` | `{"read_only":true}` | Close the registry to changes |
| `PUT /api/v1/admin/registry-mode` | `{"read_only":false}` | Resume writes |

The setting persists in the database across restarts. `multi_node` reports the
responding node's configuration. It does not count healthy replicas. The native
`indentiadb` runtime supports the same maintenance control on a single node.
Drain ongoing transfers and worker jobs before a consistent backup. A freeze
does not cancel external work already in progress, prevent direct database or
object-store access, or guarantee a point-in-time backup. For offline maintenance,
stop writers and workers after draining and retain a consistent database and
storage snapshot.

## Verification

Run the chart and worker tests with Node.js and Helm. The HTTP exercise additionally
needs a built Arsenal executable and a **disposable** local IndentiaDB Community
Edition test engine without authentication. Replace the example port with the
engine's loopback port. The script generates an isolated graph and temporary
credentials and never launches against a running Arsenal service.

```sh
node --test charts/arsenal/tests/multi-node.test.mjs registry/registry-mode.test.mjs
INDENTIADB_URL=http://127.0.0.1:52440 ARSENAL_TEST_BIN=target/debug/arsenal \
  node scripts/indentiadb/registry-ha.mjs
INDENTIADB_URL=http://127.0.0.1:52440 ARSENAL_TEST_BIN=target/debug/arsenal \
  node scripts/indentiadb/registry-ha.mjs --crash
INDENTIADB_URL=http://127.0.0.1:52440 ARSENAL_TEST_BIN=target/debug/arsenal \
  node scripts/indentiadb/registry-ha.mjs --native
INDENTIADB_URL=http://127.0.0.1:52440 \
  node scripts/indentiadb/registry-ha.mjs --oci
```

The exercise starts two processes, publishes concurrently, verifies file bytes
across nodes and tests the maintenance controls over HTTP. It stops one process,
publishes on the survivor and checks recovery on a restarted process. The
`--crash` variant sends SIGKILL to one local test process between requests.
It checks persistence of completed writes and the maintenance setting. It
reports HTTP 503 responses while retrying the idempotent request to resume
writes for up to 90 seconds. Timeouts fail the test. This exercise runs
between transactions and keeps the network connected. The
separate native run checks admin rights and a worker pausing and resuming
against the same database record as the API. The OCI run publishes a small
image through the registry path. It checks Harbor tag creation, conflict and
deletion, plus project robot access and revocation. It also checks immutable
tags and signature enforcement with a signed image and unsigned images with
and without layers. Dispose of the test database afterwards. On failure inspect the local private logs,
then remove the temporary directory printed by the script. Repeat failover
through your own load balancer and storage before production cutover.

### Browser verification

With Node.js 24 or later, install the locked web dependencies and a Playwright
Chromium browser. Build the production web UI without mocks. Run the following
from the repository root with the same disposable database as above.

```sh
pnpm --dir web build
INDENTIADB_URL=http://127.0.0.1:52440 ARSENAL_TEST_BIN=target/debug/arsenal \
  node scripts/indentiadb/registry-ha.mjs --ui
```

Set `E2E_BROWSER_CHANNEL=chrome` to use an installed Chrome browser. The test
starts a private local server and signs in with a temporary administrator.
It freezes and resumes writes, saves and reloads a tag rule, creates and
revokes a project robot, and opens peer, build and distribution controls.
It also checks the Dutch mobile layout. It does not submit an external job.

## Meerdere actieve nodes en onderhoud

Gebruik voor één registry twee of meer Arsenal-processen met `ARSENAL_RUNTIME=full`
en `ARSENAL_MULTI_NODE=true`. Zorg op alle nodes voor dezelfde versie,
IndentiaDB-URL, tenant, publieke URL, authenticatie, sleutels en gedeelde opslag.
Gebruik bij S3 dezelfde bucket en prefix, met gedeelde paden voor tijdelijke
uploads en back-ups. Synchroniseer de klokken. Laat de loadbalancer alleen
nodes met een geslaagde `/readyz`-controle gebruiken. IndentiaDB en de gedeelde
opslag blijven afzonderlijke afhankelijkheden. Twee sites met eigen databases
vereisen replicatie.

Maak eerst een consistente back-up en initialiseer de eerste beheerder op één
node. Pas het [Helm-voorbeeld](../charts/arsenal/examples/multi-node.yaml) aan
met de juiste verwijzingen naar de externe database, de Secrets en het gedeelde
ReadWriteMany-volume. Controleer het resultaat lokaal met de commando's hierboven.
Test publiceren en downloaden in beide richtingen. Haal daarna één node uit de
loadbalancer en herhaal de controles. Na onverwachte uitval kan de schrijflease
tot 60 seconden actief blijven. Controleer bij een time-out de digest voordat je
opnieuw publiceert. Om terug te gaan naar één node laat je eerst het verkeer
op de overige nodes uitlopen. Behoud de gedeelde database en opslag.

Kies als systeembeheerder **Instellingen → Schrijftoegang registry → Alleen-lezen
inschakelen**. Controleer op elke node `GET /api/v1/admin/registry-mode`.
`read_only` geldt voor de hele registry en blijft na herstart actief.
`multi_node` geeft aan of de betreffende node schrijfcoördinatie gebruikt.
De native runtime ondersteunt deze onderhoudsoptie op één node. Aanmelden,
zoeken en bestaande inhoud downloaden blijven mogelijk. Uploaden, verwijderen en
configuratie wijzigen worden geweigerd. Laat bestaande uploads en achtergrondtaken
uitlopen. Sessies, auditgegevens en statistieken kunnen blijven veranderen.
Bij een download via een proxyrepository kan Arsenal ontbrekende inhoud ophalen
en opslaan in de interne cache.
Stop voor een offline back-up ook de workers en overige schrijvers. Kies na
afloop **Schrijven hervatten** en test een nieuwe publicatie.
