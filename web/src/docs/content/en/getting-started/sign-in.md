---
title: Sign in
description: Sign in with an identity provider, your organization account or an Arsenal account, and sign out again.
order: 1
---

# Sign in

Every page of Arsenal needs a signed-in user. When your session is missing, Arsenal sends you to the sign-in page at `/login` and brings you back to the page you asked for afterwards.

## The sign-in page

The page is titled **Sign in to Arsenal**. Depending on the server it offers up to three ways in:

- **Sign in with** followed by the provider name: one button per enabled OpenID Connect or SAML provider. This is the usual way in when your organization uses single sign-on.
- **Sign in with your organization**: only on installations behind the Indentia gateway. There Arsenal first tries to sign you in automatically with the account you already use; this button retries that.
- **Username** and **Password**: an Arsenal account. Below the provider buttons this part is introduced with **or use an Arsenal account**.

**Remember me** keeps your username on this device for the next sign-in. It does not keep you signed in.

If the server does not answer, a notice **Arsenal is unavailable** covers the page and keeps retrying. Sign-in works again once the service is back.

### Single sign-on only

An administrator can set the page to offer single sign-on only (**Administration › Identity providers › Sign-in page**):

- **SSO buttons and sign-in form**: everything above. This is the default.
- **SSO button only**: the page shows the provider buttons and no username or password.
- **Straight to SSO**: there is no sign-in page; Arsenal sends you to the identity provider at once. After you sign out, the page shows **You are signed out.** and a button, so you are not signed straight back in.

These modes apply only while an OpenID Connect or SAML provider is enabled; otherwise the page shows the form. Open `/login?local` to get the full page, form included, whatever the mode. Administrators use it when the identity provider is unreachable. The setting only changes what the page shows: whether an Arsenal account may sign in with a password is decided by the server.

## Sign in with an identity provider

1. Open Arsenal. You land on **Sign in to Arsenal**.
2. Choose **Sign in with** and the name of your provider.
3. Sign in at your identity provider, including any second factor it asks for.
4. Arsenal returns you to the page you started from.

Your administrator decides which providers are offered and whether a first sign-in creates an Arsenal account. On the native backend, a provider only signs in people whose identity is already linked to an existing, active Arsenal account; the provider's groups and e-mail never make you an administrator.

## Sign in with an Arsenal account

1. Enter your **Username** and **Password**.
2. Choose **Sign in**.
3. If your account uses two-factor authentication, you see **Second factor required**. Enter the code from your authenticator app, or one of your backup codes, under **Authentication code** and choose **Verify**.

On the native backend the username is your account name and the password is the **account key** your operator issued, not a personal password.

### Two-factor enrollment at sign-in

On the compatibility backend an administrator can require two-factor authentication. The first time you sign in, Arsenal then shows a secret key and an `otpauth` URI to add to your authenticator app. Enter the 6-digit code to finish, and store the backup codes that follow: they are shown once.

> **Note:** These enrollment screens are in English only, also when the app is set to Dutch.

## Staying signed in

Arsenal renews your session in the background while the app is open. On the native backend a session lasts 15 minutes and is renewed up to eight hours after sign-in; after that you sign in again. There, disabling your account, rotating its key or changing its permissions also ends existing sessions.

## Sign out

Open the user menu (your initials, top right) and choose **Sign out**. Arsenal ends the session on the server and returns you to the sign-in page. Behind the Indentia gateway it does not sign you straight back in after you signed out.

## If sign-in fails

| Message | What to do |
|---|---|
| **Could not sign in** with **Sign-in failed: …** | Check username and password or key. Repeated failures are rate-limited for a while. |
| **Unable to load SSO providers.** | The provider list could not be loaded. Choose **Retry**, or sign in with an Arsenal account. |
| **Administrators only** on a page | You are signed in, but the page needs administrator rights. Ask an administrator. |

Identity providers are configured by administrators; see [Administration](/docs/administration/index).
