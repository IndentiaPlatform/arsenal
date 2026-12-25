---
section: Fixed
issues: [#0000]
---
- **Opening a container tag in the artifact browser no longer pops up a browser login dialog, and the image folder shows the size of every tag** (#0000). The browser reads a tag's `manifest.json` through the Artifactory layout of the repository, which Arsenal serves from the `/v2` registry route; that route only reads the `Authorization` header, so a signed-in web session was answered `401` with a `Basic` challenge and the browser asked for a password. A session whose only credential is the web-UI cookie now reads as itself (the cookie's access token as Bearer, `GET`/`HEAD` only, with the registry's own permission and scan gates). `GET /artifactory/api/v1/storage/tree` also counted a tag as a file of its image, so the image folder's rows (the tags, which the folder listing shows as folders) had no files or size; a tag is now a folder holding its manifest, with the image's bytes, while a manifest known only by digest stays a file of the image.
