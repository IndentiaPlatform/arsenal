---
section: Fixed
issues: [#38]
---
- **Updating one field inside a stored JSON document now stores the value with the right type and in the right place** (#38). The IndentiaDB store rewrote `jsonb_set` to a simpler function that kept a nested object as text and switched `true` to `1`, so a remote MCP server could lose the coordinates it had just pinned and an enabled cleanup policy came back as a number. The store now follows the PostgreSQL rules, including array positions and missing parents.
