---
section: Added
issues: [#0000]
---
- **Preserved source metadata when migrating artifacts** (#0000). Migrated OCI images now take `artifacts.created_at` from the OCI config `created` timestamp (falling back to the source listing's created/modified timestamp) instead of the import time, and migrated artifacts record a `migration` document in `artifact_metadata.properties` with source timestamps, labels, annotations and properties. A new admin-only backfill endpoint (`POST /api/v1/admin/migrations/backfill-source-metadata`) applies the same metadata and a `hosted` -> `migration` origin stamp to already-imported OCI artifacts, including signature/attestation manifests whose config carries no timestamp so repeated runs progress past them.
