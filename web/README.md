# Arsenal web

The same React client runs standalone and behind a stack gateway. It uses
`@indentia/ui` primitives, dark mode by default, a compact workspace rail,
keyboard search, English and Dutch navigation and a light theme switch. CSS
disables motion throughout the application.

See the [requirements](spec/REQUIREMENTS.md), [capability index](spec/INDEX.md)
and [delivery boundaries](spec/DELIVERY.md). The reference inventory includes
external integrations and historical requirements.

## Build and serve

Use Node.js 22+ and the pinned pnpm version. The repository carries the part
of `@indentia/ui` this app uses in [`vendor/indentia-ui`](vendor/indentia-ui/README.md),
so a clone builds on its own. To refresh it after changing the design system,
build an `@indentia/ui` checkout and run
`node scripts/vendor-indentia-ui.mjs path/to/indentia-ui`.

The stock [`docker-compose.yml`](../docker-compose.yml) builds this app into
the `web` image ([`docker/Dockerfile.web`](../docker/Dockerfile.web)), which
serves it with Caddy in front of the backend.

```sh
pnpm install --frozen-lockfile
pnpm bundle
shasum -a 256 -c arsenal-web.tar.gz.sha256
```

The archive contains only `index.html` and static assets. Serving it requires
no package manager, sibling checkout, cloud account or stack gateway. Extract
it into the web root and proxy the API under the same HTTPS origin. Use
[standalone nginx](../deploy/standalone/arsenal-web.conf) behind TLS termination.
Restrict the listener to the ingress and set the backend's `AK_EXTERNAL_URL`
to its public HTTPS origin. The sample targets `arsenal-backend:8080`. For
the native service, run the proxy in the same network namespace, set
`ARSENAL_PORT=8081` and change the upstream to `http://127.0.0.1:8081`.
Keep SPA fallback for deep links, including `/callback`. Suppress query strings
in proxy and ingress logs, including on the OIDC callback.

| Backend | Workspace and sign-in |
| --- | --- |
| Native registry on IndentiaDB | File search and transfers, grants and Model hub. Administrators can also manage model imports and releases, inspect the configured provider, run reports and track jobs. Sign in with an account key or one server-configured issuer. |
| Legacy compatibility backend | Platform and project workspace, local login, TOTP, multiple OIDC providers and optional gateway sign-in. Actions depend on enabled services and server routes. |

## Connect an identity provider

Use the **issuer** URL. The backend performs discovery. For the Stack use
[ZITADEL](https://zitadel.com/docs/apis/openidoauth/endpoints) at
`https://auth.indentia.ai`. For [Keycloak](https://www.keycloak.org/securing-apps/oidc-layers)
enter the exact realm issuer, e.g. `https://sso.example.org/realms/engineering`.
Other HTTPS OpenID Connect issuers can use the generic template.

1. Register an authorization code client at the IdP with the exact public
   redirect URI, e.g. `https://registry.example.org/api/v1/auth/sso/oidc/callback`.
   The later browser route `/callback` receives an Arsenal exchange code.
2. On the legacy compatibility backend, sign in as an administrator. Go to **Administration →
   Identity providers → Add provider**. Select a template, enter the name,
   issuer and client ID, and keep PKCE enabled. For a confidential client
   configure `client_secret_post` at the IdP and supply the secret from your secret manager.
   For a public client select **Public client with PKCE**. Saving that choice
   on an existing provider clears any old secret. Leaving the secret blank
   on a normal edit preserves existing credentials.
3. Review scopes, claim names and account creation. The initial scopes are
   `openid profile email`. Explicitly opt into provisioning or group sync if
   needed. With group sync enabled, **Provision group** reserves a provider
   group by claim value. Membership follows at sign-in.
4. Save, check the redirect URI against the backend configuration, then enable
   the provider. Keep a working local admin session. Test a new session at
   `/login?local=1`, including a permitted non-admin and an unauthorized
   account, MFA as configured, project return, refresh and logout.

The legacy compatibility backend can alternatively reconcile an environment-managed
provider on startup. See [server bootstrap](../backend/src/services/oidc_env_bootstrap.rs).
Keep that deployment configuration authoritative for the selected provider.
Never put credentials into `VITE_*`, committed files or plaintext dotenv files.
Keep secrets in a secret manager and inject them into the backend process
at startup.

### Native registry sign-in

Configure the native server through its environment. A single issuer can map
verified, immutable subject IDs to **existing, active** registry accounts.
The example contains only non-secret settings.

```sh
export AK_EXTERNAL_URL=https://registry.example.org
export OIDC_NAME=Keycloak
export OIDC_ISSUER=https://sso.example.org/realms/engineering
export OIDC_CLIENT_ID=arsenal
export OIDC_PKCE_ENABLED=true
export ARSENAL_OIDC_BINDINGS='{"https://sso.example.org/realms/engineering":{"subject-from-idp":"reader"}}'
../target/release/arsenal-indentiadb
```

Keep the tenant, blob root and database settings from the [native setup](../README.md#run-arsenal-on-indentiadb).
For ZITADEL change the name, issuer and the matching bindings key to the Stack
issuer. Use the actual subject for that application. For confidential clients
inject `OIDC_CLIENT_SECRET` from your secret manager. The default method is
`client_secret_basic`. Set `OIDC_TOKEN_AUTH_METHOD=client_secret_post` if
required. Public clients must explicitly opt into PKCE. The native flow always
uses S256. A custom CA bundle can be supplied through `ARSENAL_OIDC_CA_FILE`.

[Native OIDC](../backend/indentiadb/src/oidc.rs) accepts RS256 and ES256 ID
tokens. It uses [OpenID Connect](https://openid.net/specs/openid-connect-core-1_0.html)
discovery and token verification through the [Rust client](https://docs.rs/openidconnect/4.0.1/openidconnect/).
None of the IdP's email, display name or group claims grants administrator
rights. Configure MFA at the issuer. The browser binding and one-time state
expire after five minutes, with a further minute for code exchange. Keep
one sign-in flow on the same backend instance. A restart during sign-in
requires starting again. After exchange the usual database session rules
apply. To terminate existing sessions, revoke the account or rotate its
version. Binding changes alone affect subsequent sign-ins.

## Stack deployment

For direct OIDC use the same bundle as standalone. The separate gateway
integration is optional and requires the legacy compatibility backend. Use `pnpm bundle:stack`
for the root-mounted `arsenal-web-stack.tar.gz` and checksum. Follow the
[trusted gateway configuration](../deploy/gate-sso/arsenal-web-front.nginx.conf)
and its network policy. The gateway must strip incoming identity headers
and set its own marker. Neither the marker nor the gate secret belongs in
the browser. The provider buttons and local sign-in remain available.

For a subpath build run
`VITE_STACK=1 VITE_MOCK=0 VITE_SHOW_UNSERVED=0 ARSENAL_BASE_PATH=/arsenal/ VITE_API_BASE=/arsenal pnpm build`. Strip the prefix for static files and
every [API prefix](src/api/prefixes.ts). Set `AK_EXTERNAL_URL` to the public
base including the prefix and register the resulting callback. The standard
backend issues a root-relative redirect and a refresh cookie with an API
path. In the location that proxies to that backend, apply these response
rewrites or their gateway equivalents.

```nginx
proxy_redirect ~^(/callback[?].*)$ /arsenal$1;
proxy_cookie_path /api/v1/auth/refresh /arsenal/api/v1/auth/refresh;
```

The native callback already includes the configured public prefix. Its
`__Host-` cookies require the root path. Use a dedicated hostname when
different applications need separate session boundaries.

## Local browser checks

Use **one URL** for the native application. The local harness serves
[Arsenal](https://127.0.0.1:15248/) and [Model hub](https://127.0.0.1:15248/admin/models)
on the same HTTPS origin. It needs a disposable IndentiaDB instance bound to
loopback that accepts local requests without credentials. Never expose this
test configuration to a network. Run from this directory after installing
dependencies. The harness requires OpenSSL 3 or newer.

```sh
cargo build --locked -p arsenal-indentiadb
pnpm bundle
ARSENAL_TEST_DB=http://127.0.0.1:15341 ARSENAL_NATIVE_BIN=../target/debug/arsenal-indentiadb pnpm dev:native
```

Use the test certificate only for this local origin. Choose **Sign in with
Local demo**. This creates a browser session for a test administrator. Each
harness run creates a fresh tenant, temporary file storage, an inventory
example, a background worker, an OIDC test issuer and a local model source.
For a small import, choose `LOCAL_TEST`, repository `models`, model
`test-user/tiny` and revision `main`. This does not contact MatrixHub.
The database may retain test records after exit. Use a disposable instance.

The separate `pnpm dev:mock --host 127.0.0.1 --port 15247` server is optional.
It simulates the broader compatibility UI in the browser. Data and sessions
are isolated from the native registry. With both servers running, reproduce
the [screen report](spec/SCREENS.md) from another terminal.

```sh
reports=$(mktemp -d)
SCREEN_URL=https://127.0.0.1:15248 SCREEN_REPORT="$reports/native.json" pnpm check:screens:native
SCREEN_URL=http://127.0.0.1:15247 SCREEN_REPORT="$reports/demo.json" pnpm check:screens
node scripts/screen-report.mjs "$reports/native.json" "$reports/demo.json"
```

For the write tests, start another disposable run with `LOCAL_UI_PORT=15249`
added to the native command above. Run `pnpm check:journeys:native` against
that instance only. It submits jobs, uploads files and releases and revokes
a test model. Set `E2E_BROWSER_CHANNEL=chrome` to use an installed Chrome.

## Development and verification

```sh
pnpm dev             # API proxy defaults to http://127.0.0.1:8080
pnpm dev:mock        # browser fixtures, no API proxy
pnpm inventory
pnpm typecheck
pnpm lint
pnpm test
pnpm test:e2e
pnpm bundle
pnpm check:oidc
pnpm check:native-oidc
```

Override the development backend with `ARSENAL_BACKEND_URL`. Install Chromium
for Playwright or set `E2E_BROWSER_CHANNEL=chrome`. The two OIDC checks use
the built SPA. The first intercepts browser requests. The second runs the
native binary from `ARSENAL_NATIVE_BIN` or `../target/debug/arsenal-indentiadb`,
OpenSSL 3+, a disposable TLS issuer, and a loopback SPARQL fixture. These
checks do not require tenant credentials.

The [route guard](src/api/routes.guard.test.ts) checks client methods and
paths against the [server manifest](src/api/backend-routes.json) and an
explicit list of [source-checked additions](src/api/source-routes.json).
Unserved operations are gated in production. Refresh the manifest only on
a disposable, isolated server. The probe sends mutating requests. Inject
`AK_URL` and `AK_TOKEN` for that server from your secret manager.

```sh
ROUTES_CALLS_OUT=/tmp/web-calls.txt pnpm exec vitest run src/api/routes.guard.test.ts
node scripts/probe-routes.mjs /tmp/web-calls.txt
node scripts/inventory.mjs
```
