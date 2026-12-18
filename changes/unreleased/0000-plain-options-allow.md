---
section: Changed
issues: [#0000]
---
- **A plain `OPTIONS` request (not a CORS preflight) is now answered by the routers instead of the CORS layer** (#0000). tower-http's `CorsLayer` treated every `OPTIONS` as a preflight and answered `200` with no `Allow` header, so a client could not discover which methods a route takes. Now only a real preflight (`OPTIONS` with `Access-Control-Request-Method`) goes to the CORS layer, which answers it exactly as before. A plain `OPTIONS` gets the router's answer: on the Artifactory-compatible Access, platform and federation routes `200` with `Allow`, elsewhere `405` with `Allow`, `404` for an unknown path, and `401` where the path requires authentication. It carries no CORS headers, so a cross-origin page cannot read it.
