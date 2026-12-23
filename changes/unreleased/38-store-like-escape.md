---
section: Fixed
issues: [#38]
---
- **AQL finds files whose name contains `_` or `%` again** (#38). The IndentiaDB store read a backslash in a `LIKE` pattern as a plain character unless the statement named an `ESCAPE` character, so a search for `b_1.txt` returned nothing. A backslash now escapes by default. AQL searches on build names no longer fail with a 500 either: the store now reads `unnest` and `jsonb_array_elements` as tables.
