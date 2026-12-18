---
section: Added
issues: [#0000]
---
- **The sign-in page can offer single sign-on only, or skip itself and go straight to the identity provider** (#0000). Under **Administration › Identity providers › Sign-in page** an administrator picks one of three modes once an OpenID Connect or SAML provider is enabled:
  - **SSO buttons and sign-in form**, the default and the behaviour so far.
  - **SSO button only**: the local username and password form is hidden.
  - **Straight to SSO**: `/login` sends the browser to the identity provider at once. With several providers enabled the administrator picks which one; without a choice the page shows their buttons. After signing out the page shows a button instead, so the provider's session does not sign the user straight back in.

  `/login?local` always shows the full page, form included, so a local administrator can still sign in when the identity provider is unreachable. While no provider is enabled, or when the setting cannot be read, the page shows the form. The setting is display only: whether an Arsenal account may sign in with a password is still decided by the server (`ALLOW_LOCAL_ADMIN_LOGIN`, `SSO_DISABLE_ADMIN_BREAK_GLASS`). It is stored as `login_page` in `PATCH /api/v1/admin/settings/system` and published to the sign-in page as `ui.login_page` in `GET /api/v1/system/config`.
