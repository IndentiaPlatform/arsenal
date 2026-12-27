---
section: Fixed
issues: [#52]
---
- **Successful native Arsenal sign-ins now restore the browser session** (#52). The web client skipped `/api/v1/auth/me` because the native API omitted its readable session-presence hint; the API now sets and clears `ak_session` alongside the HttpOnly session cookie.
