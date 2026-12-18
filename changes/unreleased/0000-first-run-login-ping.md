---
section: Fixed
issues: [#0000]
---
- **A fresh install can sign in to the web UI again** (#0000). The login page polls `GET /artifactory/api/system/ping` to decide whether the service is up, and the first-run setup gate answered it with `403 SETUP_REQUIRED`. The page then covered the login form with "Arsenal is unavailable", so the admin could never sign in to change the generated password and unlock the API. The ping is now reachable while setup is pending, like `/livez` and `/readyz`. The setup instructions also name the right endpoint (`POST /api/v1/users/me/password`) and tell you to read only the first line of `admin.password`; the rest of the file is guidance text.
