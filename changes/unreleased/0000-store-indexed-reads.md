---
section: Changed
issues: [#0000]
---
- **The IndentiaDB registry store no longer scans whole tables for keyed reads, writes and joins** (#0000). On a migrated registry of 1.58M rows, most statements walked an entire table: the key indexes were rebuilt for every statement, bare column names (`WHERE id = $1`), `IN` lists, `= ANY($n)` arrays, casts and `'literal' || column` never reached the equality index, foreign keys were checked by scanning the parent and, after any DELETE, every row of every table, and LIKE, regex and `regexp_replace` patterns were compiled once per row. A join on a CTE, view or derived table re-read that relation for every left row. Each of these held the global store lock, so one slow listing made every other request answer 503.

  Key indexes now outlive the statement and are maintained by writes. Bound values of those shapes probe them; foreign keys are checked against the parent-key index and, for deleting statements, only for the rows the statement changed; compiled patterns are kept per thread; and joins on independent relations go through a hash table on the `=` terms of `ON`. Results and row order are unchanged. On the migrated registry `oci_manifests` with 10,000 bound digests went from 56 s to 0.19 s and `UPDATE artifacts` by id from 107 ms to 3 ms; in a release benchmark the storage-stats join at 10,000 objects went from 100 s to 0.14 s.
