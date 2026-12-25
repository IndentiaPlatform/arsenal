---
section: Fixed
issues: [#38]
---
- **Text taken out of a JSON document follows PostgreSQL** (#38). On the IndentiaDB store `->>` spelled a boolean as `1` or `0`, so a comparison with `'true'` never matched: the latest MCP server version was not probed again, and a served version whose edit failed could be published a second time. `#>>` now also steps into lists, a bare date is stored as a timestamp, a row that is not a conda package no longer marks its shard for a rebuild, and purging a deleted MCP server version no longer waits for its own transaction.
