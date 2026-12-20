---
section: Changed
issues: [#0000]
---
- **The Packages pages read a cached server-side package index instead of every file in the browser** (#0000). The Packages list grouped every file of every repository in the browser from one unbounded AQL `items.find`, which for a container repository read each manifest from storage, so on tens of thousands of tags one page view ran for minutes. The new `GET /artifactory/api/v1/packages/index` answers one page (`q`, `type`, `repo`, `offset`, `limit`) and `.../index/package` one package with its versions, files and properties, from an index built in keyset pages of 5,000 rows and refreshed in the background after five minutes; images come from the tag table. A caller sees what AQL would show it. The web asks for 100 packages at a time and runs search and filters on the server. On the live registry the index builds in about 4 s and later pages answer in under 0.1 s.
