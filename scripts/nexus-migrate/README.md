# Replacing a Nexus Repository 3 instance with Arsenal

`nexus_migrate.py` moves a Nexus 3 (CE or Pro) installation into Arsenal through Arsenal's
Nexus API, so clients keep their URLs, ports, credentials and anonymous access.

## 1. Run Arsenal next to Nexus

Any Arsenal deployment works. The Nexus surface is on the main port (`/service/rest`,
`/repository/...`); docker repositories with `docker.httpPort` get their own connector
listener. Keep Nexus running: nothing below writes to it.

Start it with `TERRAFORM_HOST_DISCOVERY=none`: Nexus has no terraform discovery document at
the host root (Artifactory does). With it the Nexus conformance suite passes 462 of 462.

## 2. Configuration

```bash
export NX_URL=https://nexus.example NX_USER=admin NX_PASS=...    # source admin
export AR_URL=http://arsenal:8080 AR_USER=admin AR_PASS=...      # target admin
export NX_ADMIN_PASSWORD="$NX_PASS"       # clients that log in as admin keep working
export UPSTREAM_AUTH_DOCKER_HUB_PROXY=... # one per proxy with upstream credentials
export DOCKER_PORT_MAP=5000:15000,8082:18082   # only while both run on one host
python3 nexus_migrate.py config
```

`config` copies, in order: active realms (the `DockerToken` realm decides docker's Bearer
challenge and anonymous pulls), SSRF protection, trust-store certificates (an internal CA
for a proxy of an internal host), cleanup policies, custom roles, the admin password, the
anonymous user's roles, anonymous access, routing rules and every repository (groups after
their members). Upstream passwords and tokens are not readable through the Nexus API: the
script warns for every proxy that has upstream authentication and no `UPSTREAM_AUTH_<REPO>`.
Local users other than `admin` are listed, not created (Nexus exports no password hashes).

Re-running is safe: existing repositories are updated, existing policies replaced.

## 3. Hosted content

```bash
python3 nexus_migrate.py content                 # every hosted repository
python3 nexus_migrate.py content --only npm-hosted pypi-hosted
```

raw and maven2 are copied by path, npm/pypi/nuget through the components upload (in the
source's upload order, so npm's `latest` ends where the source has it), docker with skopeo
between the two connectors (`DOCKER_SRC_<REPO>` / `DOCKER_DST_<REPO>` = `host:port`; an
ssh tunnel reaches a connector the source host does not publish). skopeo reads the
credentials from a temporary 0600 auth file and verifies TLS on both sides; set
`DOCKER_SRC_TLS_VERIFY=false` / `DOCKER_DST_TLS_VERIFY=false` for a plain-HTTP or
self-signed connector. Proxy caches are not
copied: they refill from the upstreams.

An asset the source itself cannot serve (`BLOB DATA LOSS ... missing from storage` in the
Nexus log) is reported as `ERR source 500` and cannot be migrated from Nexus.

## 4. Verify with real traffic

```bash
# GET paths clients requested, e.g. from the reverse proxy's access log (status 200)
awk '$9==200 && $6=="\"GET" {print $7}' access.log | grep '^/repository/' | sort -u > paths.txt
python3 nexus_migrate.py verify paths.txt --jobs 8 --out verify.json
```

Every path is fetched anonymously from both; the report counts identical bodies, bodies
equal after the base URL, differing bodies and status differences per repository. Expected
differences: proxy metadata that changed upstream since Nexus cached it (cargo index, wolfi
`APKINDEX`, npm `time.modified`), PyPI simple pages (same links, other HTML layout) and the
order of versions in merged maven-metadata.xml.

## 5. Cut over

Point whatever serves the Nexus host name and the docker ports at Arsenal (a reverse proxy
upstream, a DNS record or a load-balancer backend) and keep Nexus stopped but intact until
the clients have run a full day; switching back is the same change in reverse.
