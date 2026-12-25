# Registry operations

The Distribution, Governance and Runtime APIs require an administrator with
instance-wide access. A repository-scoped token is insufficient. The same
restriction applies to Dragonfly.

## Preheat an OCI image

Use **Administration → Distribution → Dragonfly preheat** to warm a Dragonfly
seed peer before clients pull a large image. Clients must already use the same
Dragonfly deployment. A successful job says nothing about whether a particular
client routes its pulls through that deployment.

Configure the backend with the following settings.

| Setting | Meaning |
| --- | --- |
| `DRAGONFLY_MANAGER_URL` | HTTPS origin of Dragonfly Manager, for example `https://manager.example.org` |
| `DRAGONFLY_REGISTRY_URL` | HTTPS origin that serves Arsenal's OCI API and is reachable by Dragonfly |
| `DRAGONFLY_TOKEN` | Manager personal access token with job access. Inject through the secret manager or mount through `DRAGONFLY_TOKEN_FILE`. |

Use dedicated origins without credentials, paths, query strings or fragments.
The Manager and seed peer need pull access to the manifest and layers. Arsenal
never forwards the administrator's credential, accepts a caller-selected
registry or sends registry passwords in a job. The default is one seed peer.
See [registry distribution](registry-distribution.md) for all-peer preheat,
cluster selection, automatic preheat and external OCI delivery. Install and
configure the Dragonfly peers separately.

With an authenticated admin session, submit an image path relative to the
registry and a tag or lowercase SHA-256 digest. Prefer a digest for immutable
releases.

```http
POST /api/v1/dragonfly/preheat
Content-Type: application/json

{"image":"local/team/app","reference":"v1.0.0"}
```

Arsenal requests `/v2/local/team/app/manifests/v1.0.0` on the configured
registry via the [Dragonfly jobs API](https://d7y.io/docs/v2.2.0/advanced-guides/preheat/).
An example HTTP 202 response is shown below.

```json
{"id":13,"type":"preheat","state":"PENDING"}
```

Use **Refresh status** or `GET /api/v1/dragonfly/preheat/13`. Wait for
`SUCCESS` before relying on a warm cache. A 503 indicates missing or invalid
configuration. A 502 indicates that the Manager request failed or the response
was unusable. Check Manager before resubmitting an ambiguous timeout to avoid
duplicate jobs. The API only returns the job ID, type and state.

Edge health checks and release bundle previews are independent of preheat.
Release bundle previews accept only `dry_run: true`. A completed preview transfers zero bytes.

## Xray-compatible research fields

Scanning and policy enforcement use the scanner's severity. To show additional
vendor research, an operator may point `ARSENAL_XRAY_RESEARCH_FILE` at a
trusted, read-only JSON file containing data they are authorized to serve to
report readers. No vendor data ships with Arsenal. The backend reads the file
once at initialization. Restart after replacing it and generate new reports.

The following record is synthetic.

```json
[
  {
    "cve": "CVE-2099-1234",
    "research": {
      "jfrog_research_severity": "High",
      "short_description": "Example advisory",
      "full_description": "Example assessment for a test package.",
      "remediation": "Upgrade the test package."
    }
  }
]
```

The catalog accepts up to 16 MiB. Use a single record per CVE, nonempty text
and a severity of Low, Medium, High or Critical. An invalid or duplicate
record disables the entire catalog and logs a warning. Without a trusted
match, vendor fields remain absent. A match requires an OSV finding with
exactly one distinct CVE. The extra rating appears as `jfrog_severity` in v1
and v2 violation reports. Graph vulnerabilities carry `extended_information`.
Custom issues cannot introduce vendor ratings.

For SPDX 3 exports with VEX, a single-component OSV finding on an npm package
can reference an exact, newer fixed release. The
[fixedIn relationship](https://spdx.github.io/spdx-spec/v3.0.1/model/Security/Classes/VexFixedVulnAssessmentRelationship/)
targets a separate package outside the deployed inventory. The installed
version keeps its vulnerability and CVSS assessments. Ambiguous multi-component
findings do not generate a fixed claim.

## Identity and inventory

Set `OIDC_ISSUER` and `OIDC_CLIENT_ID` explicitly. Confidential clients also
require `OIDC_CLIENT_SECRET`. For a public client, opt in with
`OIDC_PKCE_ENABLED=true` and register the callback with the identity provider.

The [snapshot collector](../scripts/runtime-collector/collect-snapshot.sh)
requires an explicit cluster context. A snapshot replaces the cluster inventory
in one transaction. A matched digest establishes presence in Arsenal. Only a
completed, complete local scan for that checksum supplies vulnerability counts.
An unscanned workload has no count. Governance evaluates structured rules and
supports policy-wide waivers. Rego execution is unavailable.
