---
section: Fixed
issues: [#52]
---
- **The native runtime now tells the web client when a browser session may exist** (#52). It previously set only the HttpOnly session cookie, so the client skipped its session check and returned to the login page after successful SSO.
