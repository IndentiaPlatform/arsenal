# UI survey of the original web UI [LATER]

Everything in this file is tagged **[LATER]**. The MVP is API-first, so no screen here is in MVP scope.

## Status: blocked at sign-in, only the login screen was captured

Only the login screen could be surveyed. All four target screen groups are still uncovered: the repository list, the create-repository flow, the package/artifact detail view, and the scanning screens (policies, watches, violations).

Two things blocked the survey in this run:

1. **Opening the site needs approval.** `web_site_open` was refused with `consent_required`: running the site's scripts needs the operator's OK in craft-anything. This node runs unattended, so it did not grant that approval on the operator's behalf.
2. **Sign-in can't run unattended.** `web_site_sign_in` opens a visible window and waits for a person to type the credentials. The tool never takes a password, so it can't use `EP_ORIG_USER`/`EP_ORIG_PASSWORD` from the environment. No saved sign-in exists for the host: both earlier captures report `signed_in: false`.

As a result, nothing behind the login was reachable. We can't tell from outside whether the scanning screens are licensed on this instance; that is recorded as an open question below.

### Evidence available

Neither capture folder carries a craft-anything evidence id inside `capture.json`, so the folder names are used as ids:

| Evidence id | What it is |
|---|---|
| `ui-login-161007` | Early load of `/ui/login/`. Page title "JFrog", shows only a loading spinner and logo. Not yet a sign-in page (`sign_in_page: false`). |
| `ui-login-settled` | `/ui/login/` after settling. Page title "Login - JFrog", detected as a sign-in page (`sign_in_page: true`, `signed_in: false`). |

## Screen: Login [LATER]

- **User task.** Prove who you are before reaching any repository, package or security screen. [`ui-login-settled`]
- **Information shown.**
  - A large product logo on the left. [`ui-login-settled`]
  - A "Welcome" heading above a single sign-in form on the right. [`ui-login-settled`]
  - No links to sign up, recover a password or use SSO were found on the page. [`ui-login-settled`]
- **Actions offered.**
  - Enter a username and a password. [`ui-login-settled`]
  - Tick "Remember me" to keep the session. [`ui-login-settled`]
  - Press a single green "Login" button to submit. [`ui-login-settled`]
- **Loading behaviour.** Before the app has loaded, the page shows only a spinner and the logo, with no form. Clients and tests should wait for the form to appear. [`ui-login-161007`]
- **Look and feel** (for a future UI only). Sans-serif type at 14px body size, a white or very light grey background, a dark green primary button, 4px corner radius, and 40px-tall inputs. On a phone-width screen the layout stacks with no sideways scrolling. [`ui-login-settled`]

## Screens not captured [LATER]

These are the screens the task asked for. None was captured, so this file makes no claims about what they show or allow.

| Screen | Evidence folder it should land in | Status |
|---|---|---|
| Repository list | `evidence/ui-repo-list/` | Not captured: behind login |
| Create-repository flow | `evidence/ui-repo-create/` | Not captured: behind login |
| Package/artifact detail | `evidence/ui-artifact-detail/` | Not captured: behind login |
| Scanning: policies | `evidence/ui-scan-policies/` | Not captured: behind login, licence unknown |
| Scanning: watches | `evidence/ui-scan-watches/` | Not captured: behind login, licence unknown |
| Scanning: violations | `evidence/ui-scan-violations/` | Not captured: behind login, licence unknown |

## To unblock (operator action)

1. Allow `web_site_open` and `web_page_states_capture` for this project in the craft-anything settings, or approve them when asked.
2. Run `web_site_sign_in` on `<EP_ORIG_URL>/ui/login/` once and sign in by hand in the window that opens. The saved session is then used by later captures automatically.
3. Re-run this node. It will capture each screen with `web_site_capture` + `web_page_states_capture` into the folders listed above.

## Open questions

- Are the scanning screens (policies, watches, violations) licensed and enabled on the original instance? This can only be checked after sign-in.
- Does the login page offer SSO or other sign-in methods once it is configured? None is visible on this instance. [`ui-login-settled`]
