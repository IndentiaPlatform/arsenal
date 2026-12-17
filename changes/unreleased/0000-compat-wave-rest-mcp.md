---
section: Added
issues: [#0000]
---
- **The platform MCP endpoint and the AI Catalog MCP Registry, both off by default** (#0000). While no integration is provisioned, `/mcp` and its discovery documents answer `403` "MCP server is not enabled by the platform administrator." An admin can provision the integration with `POST /mcp/admin/platform-integrations/provision`. `/mcp` is then a stateless JSON-RPC endpoint for bearer tokens, with read-only `list_repositories` and `get_system_info` tools that act as the caller, plus an OAuth protected-resource document.

  With `ai_catalog.enabled` set, admins can register MCP servers at `/ml/core/api/v1/mcp-registry/custom-server`: remote servers (https, `STREAMABLE_HTTP` or `SSE`) and local servers from an npm `.tgz` in a local repository. A refused request answers with the original's `{code, message}` and stores nothing. Both switches live in `compat_lt_settings` (migration `1200`, registry table `1211`), and with them off the answers are those of an instance without the feature.
