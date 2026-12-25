# Compatibility surfaces and vendor identifiers

Arsenal implements REST and wire-protocol compatibility surfaces for other
artifact platforms so that existing clients can talk to it without changes:
the Artifactory, Access, Lifecycle, Evidencing and Xray-shaped APIs under
`/artifactory`, `/access`, `/lifecycle`, `/evidence`, `/event` and `/xray`, the
Nexus-shaped URL space under `/service/rest`, `/repository` and `/v1`, and the
Harbor v2.0 API described in [harbor-api.md](harbor-api.md).

These surfaces exist solely to describe interoperability. Arsenal is not
affiliated with, endorsed by, or supported by any of the vendors or projects
named in this repository; product names and compatibility endpoints are used
under the nominative fair use / interoperability exception and do not imply
sponsorship. The trademark notices are in [NOTICE](../NOTICE) and the
[introductory disclaimer](../README.md#arsenal), and the generated dependency
and data attributions are in [THIRD_PARTY_NOTICES](../THIRD_PARTY_NOTICES).

## Why the Artifactory-shaped identifiers are present

Stock clients (the JFrog CLI, Maven/Gradle plugins, `jf` and third-party
tooling) expect specific response headers, paths and body shapes on the
Artifactory-compatible URL space. Some of those identifiers name the product
they were originally written for. They are protocol values, not a claim that
this server is Artifactory or its origin:

| Identifier | Where | Why |
| --- | --- | --- |
| `X-JFrog-Version: Artifactory/<version> <revision>` | every `/artifactory` response (`backend/src/compat/platform/system.rs`) | version probe header expected by Artifactory clients; the value matches `GET /artifactory/api/system/version` |
| `jfrt@artifact-keeper` | `GET /artifactory/api/system/service_id` | service-id shape clients parse; the suffix names Arsenal's own service, not JFrog's |
| `X-JFrog-Art-Api` | request header | Artifactory API-key authentication header accepted on the compatible URL space |
| `WWW-Authenticate: Basic realm="Artifactory Realm"` | `/artifactory` OCI/auth challenges | realm string expected by existing clients; see `backend/src/compat/oci.rs` |
| `jfrog-cli` in examples and fixtures | docs, tests, `backend/src/compat/workers/catalogue.json` | sample client user-agent/agent values, not branding |
| `/artifactory`, `/access`, `/xray`, `/lifecycle`, `/evidence`, `/event` | route prefixes | URL spaces the compatible clients call |

The Nexus-compatible URL space deliberately identifies itself with
`Server: Arsenal/... (COMMUNITY)` (`backend/src/compat/nexus/mod.rs`) rather
than impersonating a Nexus version string. The Artifactory-shaped header and
the service id exist because clients and upstream conformance tests expect
them; keep them stable, keep this document and the trademark notices in
`NOTICE`/`README.md` with them, and do not add JFrog logos or other
origin-implying branding anywhere in the product or its UI.

No JFrog source code, binaries or documentation is vendored in this
repository. The migration client (`backend/src/services/artifactory_client.rs`)
is an independent implementation of the public REST API, and the compatibility
layer is built from observable behaviour and public API schemas.

## Adding or changing a compatibility identifier

When a change adds another header, route or body field that names another
vendor's product:

1. Confirm an unmodified stock client or published schema requires it.
2. Document it in the table above and reference this page from the code
   comment where it is emitted.
3. Keep the attribution/disclaimer text in `NOTICE` and `README.md` intact
   (including the trademark section) and make sure the change ships with the
   licence and notice files in release archives and container images.
