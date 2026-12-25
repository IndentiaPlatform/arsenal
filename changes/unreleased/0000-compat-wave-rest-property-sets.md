---
section: Added
issues: [#0000]
---
- **Property sets (`/artifactory/api/propertysets`)** (#0000). Admins can create, list, read and replace property sets. Their properties are normalised to `{name, predefinedValues, propertyType}`, with type `ANY_VALUE` by default. `POST /ui/propertysets/deletePropertySet` deletes sets with the original's mixed `200`/`404` answer and removes them from every repository's `propertySets`. `DELETE` on the REST route answers `405`, as on the original.
