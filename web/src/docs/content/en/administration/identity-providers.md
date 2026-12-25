---
title: Identity providers
description: How OpenID Connect sign-in works in Arsenal and what the Identity providers screen shows.
order: 1
---

# Identity providers

Arsenal can let people sign in through an OpenID Connect (OIDC) issuer such as ZITADEL or Keycloak. How you set that up depends on the runtime.

## On the IndentiaDB runtime

The native runtime supports **one issuer per instance**. The server operator configures it with environment variables; there is nothing to edit in the browser. See [OIDC setup](/docs/operations/oidc-setup) for the full procedure.

### The Identity providers screen

Open **Identity providers** at `/admin/oidc` (administrators only). The screen shows:

- **OpenID Connect**: the configured provider name followed by **Configured**, or **No provider configured**.
- **Redirect URI**: the exact callback address to register at the issuer, for example `https://registry.example.org/api/v1/auth/sso/oidc/callback`.

The screen is read only. It reminds you that the runtime uses existing accounts and that the operator sets the issuer, client and account bindings on the server.

### How sign-in maps to accounts

OIDC never creates accounts on this runtime. The operator lists, per issuer, which OIDC subject (the immutable `sub` claim) belongs to which existing Arsenal account. At sign-in Arsenal:

1. verifies the ID token (signature RS256 or ES256, nonce, audience, issuer and PKCE S256),
2. looks up the subject in the binding list for that exact issuer,
3. starts a session for the bound account, if that account exists and is active.

An unknown subject, a disabled account or any verification failure ends at `/callback?error=access_denied` and the sign-in page.

> **Note:** No claim from the issuer (e-mail, name, groups) grants rights. Administrator status and repository grants always come from the Arsenal account. Configure multi-factor authentication at the issuer.

### Timing and sessions

- The sign-in attempt and its one-time state expire after five minutes, plus one minute for the code exchange.
- The pending sign-in is held in memory by the server process. Keep one sign-in on the same instance; after a restart the user starts again.
- After sign-in, normal session rules apply: a session lasts 15 minutes, is renewed automatically while the page is open, and ends at the latest eight hours after sign-in.
- Changing a binding affects only later sign-ins. To end existing sessions, disable the account or rotate its key (see [Accounts and grants](/docs/administration/accounts-and-access)).

### Signing in

When a provider is configured, the sign-in page at `/login` shows a button **Sign in with** followed by the provider name, above the form for an account name and key. Without a provider, only the form is shown.

## On the legacy compatibility backend

The legacy compatibility backend manages providers in the browser. The **Identity providers** screen at `/admin/oidc` then offers:

- **Add provider**, with a **Template** (OpenID Connect, ZITADEL or Keycloak), **Display name**, **Issuer URL**, **Client ID**, **Client secret** or **Public client with PKCE**, **Scopes** (default `openid profile email`) and **PKCE (S256)**.
- **Create users on first sign-in** to provision accounts.
- Under **Claims and groups**: `username_claim`, `email_claim`, `groups_claim` and **Synchronize group memberships**.
- Per provider: **Edit provider**, **Enable** or **Disable**, **Provision group** (with group sync on) and **Delete**.

New providers start disabled. Leaving the secret blank on an edit keeps the stored secret; switching to a public client clears it. Keep a working local administrator session until a test sign-in succeeds. In a Stack build, `/login?local=1` skips the automatic gateway sign-in so you can test with the form.
