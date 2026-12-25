---
section: Fixed
issues: [#0000]
---
- **Browsing a large docker repository no longer hangs** (#0000). The artifact browser asked for the root of a container repository and the server built the whole image tree first: up to 10,000 tags, each with its manifest read from storage, only to show a handful of top-level folders. A repository with tens of thousands of tags never answered. Folders above the tag level are now listed from the image names and tags alone (one query, no storage reads), both in the storage API and in `?list&deep=0`, and a folder's details no longer synthesise the files below it. A folder listing that still takes longer than 45 seconds now shows an error with a retry button instead of loading rows forever.
