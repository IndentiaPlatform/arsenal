---
section: Added
issues: [#0000]
---
- **Access v2 group API, and admin groups grant admin rights** (#0000). `POST/GET/PATCH/DELETE /access/api/v2/groups[/<g>]` and `PATCH /access/api/v2/groups/<g>/members` (`add`/`remove`) manage the same groups as `/artifactory/api/security/groups`. A taken name gets `409`, a name containing `/ \ : ; | ? < > * "` gets `400`, and the list is a `limit` + `cursor` page of `{group_name, uri}`. Deleting a group keeps its users. A group with `admin_privileges` is never auto-join, and its members act as admins on the compatibility routes. A token's action ceiling and repository restriction still apply to them.
