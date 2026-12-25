---
section: Added
issues: [#0000]
---
- **Build events and the JSON build delete** (#0000). Publishing a build run (`PUT /artifactory/api/build`) raises `build.uploaded`, a promotion that records its status raises `build.promoted`, and every run a delete removes raises `build.deleted`, including runs discarded by retention. Each event carries `build_name`, `build_number` and `build_started`, the run's `started` exactly as it was published. The events are matched on the build name (`anyBuild`, `selectedBuilds`, include/exclude patterns). `POST /artifactory/api/build/delete` with `{"buildName", "buildNumbers", "deleteArtifacts", "deleteAll"}` used to answer `405`; it now deletes like `DELETE /artifactory/api/build/<name>` and needs the `delete:artifacts` scope.
