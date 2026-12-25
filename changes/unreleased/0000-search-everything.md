---
section: Changed
issues: [#0000]
---
- **Search covers every type by default** (#0000). The header search, the command palette and the `/search` page started on artifacts, so finding a build, a package or a release bundle meant picking its type first. "Everything" is now the first and default choice: `/search?q=` without a `type` searches artifacts, packages, builds and release bundles at once, shows a count per type that links to that type's own results, the first five packages, builds and release bundles, the full artifact table with its repository filter and paging, and one line naming the types without a hit. A `type` in the address still searches only that type, so existing links keep working.
