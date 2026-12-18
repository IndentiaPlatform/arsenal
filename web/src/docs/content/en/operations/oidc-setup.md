---
title: OIDC setup
description: Connect one OpenID Connect issuer, such as ZITADEL or Keycloak, to the IndentiaDB runtime and bind its users to Arsenal accounts.
order: 5
---

# OIDC setup

The IndentiaDB runtime accepts one OpenID Connect issuer per instance. The issuer proves who someone is; Arsenal decides what that person may do. No account is created automatically and no claim grants rights.

## Before you start

- Arsenal runs behind HTTPS on its public origin (see [TLS and reverse proxy](/docs/operations/tls-and-reverse-proxy)).
- The server can reach the issuer over HTTPS.
- You have a working administrator account with a key, so you can still sign in if OIDC fails.

## 1. Register a client at the issuer

Create an OpenID Connect client for the authorization code flow, with this exact redirect URI:

```text
https://registry.example.org/api/v1/auth/sso/oidc/callback
```

Replace the origin with your `AK_EXTERNAL_URL`. The **Identity providers** screen (`/admin/oidc`) shows the URI the web client expects.

Choose one client type:

| Client type | Arsenal settings |
| --- | --- |
| Confidential (with secret) | `OIDC_CLIENT_SECRET`. The secret is sent with HTTP Basic by default; set `OIDC_TOKEN_AUTH_METHOD=client_secret_post` if the issuer expects it in the body. |
| Public (no secret) | `OIDC_PKCE_ENABLED=true`. Without it, the server refuses to start. |

Arsenal always uses PKCE with S256 and requests the scopes `openid`. ID tokens must be signed with RS256 or ES256.

Issuer examples:

- Keycloak: the realm issuer, for example `https://sso.example.org/realms/engineering`.
- ZITADEL: the instance issuer, for example `https://auth.example.org`.

Enter the issuer exactly as the issuer announces it in its discovery document, without `/.well-known/openid-configuration`.

## 2. Create or pick the Arsenal accounts

Every person who signs in through OIDC needs an existing, active Arsenal account with the right grants. Create them with the operator CLI (see [Accounts and grants](/docs/administration/accounts-and-access)). The CLI requires a key at creation; you do not have to hand that key out.

Then look up each person's **subject** (`sub` claim) at the issuer. Use the immutable subject ID, not an e-mail address or user name.

## 3. Configure Arsenal

Set the variables on the API process and restart it. Only non-secret values are shown; inject `OIDC_CLIENT_SECRET` through your secret manager.

```sh
export AK_EXTERNAL_URL=https://registry.example.org
export OIDC_NAME=Keycloak
export OIDC_ISSUER=https://sso.example.org/realms/engineering
export OIDC_CLIENT_ID=arsenal
export OIDC_PKCE_ENABLED=true
export ARSENAL_OIDC_BINDINGS='{"https://sso.example.org/realms/engineering":{"<subject-id>":"reader","<other-subject-id>":"operator"}}'
```

`ARSENAL_OIDC_BINDINGS` is keyed by issuer. The server only uses the entry for the exact `OIDC_ISSUER`, and refuses to start if it is missing or empty. If the issuer uses a private CA, set `ARSENAL_OIDC_CA_FILE` to a PEM bundle.

## 4. Test

1. Open `/admin/oidc` and check that the provider shows **Configured**.
2. In a private browser window, open `/login` and choose **Sign in with** plus the provider name.
3. Sign in as a bound user and check **My access**.
4. Sign in as an issuer user who is not bound. You should land back on the sign-in page.
5. Check that multi-factor authentication is enforced at the issuer, because Arsenal does not add its own.

## Troubleshooting

| Symptom | Likely cause |
| --- | --- |
| Server does not start: `Missing exact OIDC_ISSUER binding` | The bindings have no key that equals `OIDC_ISSUER` character for character. |
| Server does not start: `A public OIDC client requires explicit OIDC_PKCE_ENABLED=true` | No client secret and PKCE not enabled. |
| Server does not start: `Expected an HTTPS URL without user info, query or fragment` | `OIDC_ISSUER` or `AK_EXTERNAL_URL` is not a plain HTTPS URL. |
| The sign-in button returns `502` | Discovery failed: the issuer is unreachable, its certificate is not trusted, or it advertises a non-HTTPS endpoint. Discovery results are cached for five minutes. |
| Back on the sign-in page after the issuer | Subject not bound, account disabled, token check failed, or the attempt took longer than five minutes. |
| Back on the sign-in page after a restart | Pending sign-ins live in memory. Start again. |
| `429` on the sign-in button | More than 2,048 sign-ins are pending at once. |

## Legacy compatibility backend

The legacy backend supports several providers, managed in the browser, plus LDAP and SAML. It can also reconcile one provider from environment variables at start-up. That set-up does not carry over: the IndentiaDB runtime imports no provider settings, passwords or MFA enrolments.
