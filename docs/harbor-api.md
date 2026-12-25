# Harbor REST compatibility

Arsenal exposes a subset of the [Harbor v2.0 REST contract](https://github.com/goharbor/harbor/blob/main/api/v2.0/swagger.yaml) at `/api/v2.0`. Use the same Arsenal host and credentials as for OCI. Image clients continue to push and pull through `/v2/`.

For an image such as `registry.example.org/docker-hosted/team/app:v1`, the project is the Arsenal container repository key `docker-hosted`. The Harbor repository is `team/app`. The artifact is its manifest digest. The response groups all tags for this digest in that image. A tag or a digest can select an artifact. Encode nested image paths as `team%252Fapp`. The API also accepts `team%2Fapp` if the proxy preserves encoded slashes.

Only `GET /ping` and `GET /health` are public. Health checks the core and its database. Other routes use Arsenal compatibility authentication, including Basic authentication with an Arsenal API token. Repository permissions and token restrictions apply before counts, search and pagination. Tag and artifact writes also require an Authorization header accepted by the OCI registry.

## Managing project robots

In the full Arsenal runtime, an administrator can open **Access tokens → Project robots** at `/admin/tokens`. Choose **New robot**, select a single repository, select **Pull only** or **Pull and push** and set the lifetime in days. Copy both the issued account name and the token into your secret manager. After **Done** the token is no longer visible. To stop access, select **Revoke** on that robot and confirm the account name. This disables the account first, then removes its grants and credentials.

In de volledige Arsenal-runtime open je als beheerder **Toegangstokens → Projectrobots** op `/admin/tokens`. Kies **Nieuwe robot**, selecteer één repository, kies **Alleen pullen** of **Pullen en pushen** en stel de geldigheid in dagen in. Bewaar de uitgegeven gebruikersnaam en het token in je geheimenbeheerder. Na **Klaar** is het token niet meer zichtbaar. Kies **Intrekken** en bevestig de accountnaam om de toegang te stoppen. Arsenal schakelt eerst het account uit en verwijdert daarna de rechten en aanmeldgegevens.

## Routes

All paths below are relative to `/api/v2.0`. In the table, `P` stands for `/projects/{project}`, `R` for `P/repositories/{image}` and `A` for `R/artifacts/{reference}`.

| Method | Path | Behavior |
| --- | --- | --- |
| GET | `/systeminfo`, `/users/current` | Arsenal version, project creation restriction and robot prefix, or the authenticated user. |
| GET | `/statistics`, `/search?q=team` | Visible project and image counts or matching project and repository names. |
| GET, HEAD, POST | `/projects` | List, check existence with `?project_name=…`, or create a local Docker repository. Creation requires an unrestricted administrator and defaults to private. |
| GET, PUT | `P` | Read or change visibility and quota with native Arsenal permissions. Project details accept a name or numeric project ID. Use `X-Is-Resource-Name: true` for numeric names. Use the project name for image operations. |
| GET | `P/summary`, `P/metadatas` | Project counts and storage limit, or the public flag. |
| GET, PUT | `P/metadatas/public` | Inspect or change the public flag using `{"public":"true"}` or `{"public":"false"}`. |
| GET | `P/repositories`, `R` | List images or inspect a single image. |
| GET | `R/artifacts`, `A` | List or get a manifest, with optional tag, label, immutability and scan information. |
| DELETE | `A` | Delete by digest using the native OCI handler. **All tags of that digest in this image are affected**, even if the reference is a tag. |
| GET, POST | `A/tags` | List tags or create a new alias with `{"name":"release"}`. An existing name returns 409. |
| DELETE | `A/tags/{tag}` | Remove only this tag. A concurrent change of digest returns 412. |
| POST | `A/scan` | Submit a native scan as an unrestricted administrator. A 202 acknowledges submission. |
| GET | `A/additions/vulnerabilities` | Get a complete, local vulnerability report for the matching image checksum in version 1.1 format. |
| GET, POST | `/labels` | List visible project labels or define one as an unrestricted administrator. |
| GET, PUT, DELETE | `/labels/{id}` | Read, replace or delete a project label. A replacement keeps its ID and attachments. A label in use returns 409 on deletion. |
| POST, DELETE | `A/labels`, `A/labels/{id}` | Attach by posting `{"id":123}` or detach by ID. Requires write access. |
| GET, POST | `/robots` | List or create project robots as an unrestricted administrator. |
| GET, PUT, DELETE | `/robots/{id}` | Inspect grants, change `disable` or `description`, or remove the robot and its repository grants. |

### Requests and storage

* Project creation accepts `{"project_name":"images","metadata":{"public":"false"},"storage_limit":1073741824}`. A positive storage limit is in bytes. Use `-1` to clear the limit. The top-level boolean `public` is also accepted. Existing internal repositories are shown as non-public.
* Project labels use `{"scope":"p","project_id":123,"name":"release","color":"#007acc","description":"Approved build"}`. Definitions are native repository labels under `harbor.project.`. Attachments use native artifact labels under `harbor.artifact.` and store the manifest digest. A moved tag does not transfer approval to a different digest. Retaining a label requires at least one of the originally labelled manifest rows to survive.
* A robot is an Arsenal service account with the reserved name prefix `svc-harbor-`. A creation request grants `pull`, optionally with `push`, to exactly one repository. The account grant and the API token both restrict access. Only accounts with the project robot prefix and a corresponding Arsenal-issued robot token record appear here. `duration` is in days, default 30. A value of `-1` leaves expiry to the native token policy. The create response is the only one that returns a secret. Store the returned credential in a secret manager.

```json
{
  "name": "build",
  "level": "project",
  "duration": 30,
  "permissions": [{
    "kind": "project",
    "namespace": "docker-hosted",
    "access": [
      {"resource": "repository", "action": "pull"},
      {"resource": "repository", "action": "push"}
    ]
  }]
}
```

### Listing and limits

Lists support `page` from 1, `page_size` from 1 to 100 (default 10), `X-Total-Count` and previous/next `Link` headers. Combine exact filters and substring filters with commas, for example `q=name=~team`. Prefix a sort field with `-` for descending order. Numeric IDs are stable projections of Arsenal identifiers. They are local to the Arsenal database.

| List | Supported `q` fields | Sort fields |
| --- | --- | --- |
| Projects | name, public | name, creation_time, update_time, repo_count |
| Repositories | name | name, artifact_count, creation_time, update_time |
| Artifacts | digest, tags (including `tags=*` and `tags=nil`) | digest, push_time, size |
| Tags | name | name, push_time |
| Labels | name, scope, project_id | name, creation_time |
| Robots | name, level | name, creation_time, update_time |

Use `with_tag=false` to omit tags. Use `with_label=true` or `with_scan_overview=true` to request additional data. Tag entries include the current immutable status. The latest local image scan must match the current checksum. No matching scan yields an empty overview and a 404 for the report. An incomplete scan has no success summary and the report returns 412.

The catalog reflects current native OCI references. Historical digests without an indexed reference and uncached upstream images are outside this view. Size comes from Arsenal's manifest artifact or the stored manifest when the corresponding artifact is absent. Project deletion, repository deletion, Harbor instance administration, global labels, system robots, proxy-project creation, signature and SBOM expansion, retention and replication configuration are outside this API subset. Use Arsenal's native management APIs for their supported equivalents. Unsupported routes and unsupported filter expressions return 501. Unsupported methods on known routes return 405. Errors use the Harbor `errors` array.
