---
section: Fixed
issues: [#38]
---
- **Storage garbage collection and virtual repository scans work on the IndentiaDB store** (#38). The store rejected SQL these paths rely on: an `UPDATE ... FROM ... RETURNING` that reads a joined table, so the collector could not claim an object, and a recursive query whose later terms use the column names of the first, so the members of a nested virtual repository could not be resolved. RPM metadata rebuilds, which compare row values, no longer fail either.

  The store now also evaluates scaled and parameterised intervals, `EXTRACT(EPOCH ...)`, `make_interval`, array slices, row-value assignment and `concat_ws`, and `now()` stays the same for the whole statement, as in PostgreSQL.
