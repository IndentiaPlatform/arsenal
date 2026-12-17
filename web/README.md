# Indentia Arsenal — web UI

Vite + React + TypeScript single-page app, built on the Indentia design system
(`@indentia/ui`, consumed via `file:../../indentia-ui`; run `pnpm build` there first).
`pnpm build` emits a static bundle in `web/dist/` for the Rust backend to serve.

## Commands

```bash
pnpm install
pnpm dev          # http://127.0.0.1:15173, proxies the API_PREFIXES of src/api/prefixes.ts (/artifactory /access /lifecycle /event /evidence /onemodel /router /api) -> 127.0.0.1:8080
pnpm dev:mock     # same, but msw answers every call in the browser (no backend; login admin/password)
pnpm test         # vitest + Testing Library + msw
pnpm test:e2e     # Playwright against dev:mock (pnpm exec playwright install chromium once)
bash CHECK.sh     # frozen install, typecheck, lint, unit tests, build
```

Override the proxy target with `ARSENAL_BACKEND_URL`.

## Layout

- `src/api/` — typed client. Domain data only via the public REST surface
  (`/artifactory/api/...`, `/access/api/...`, `/lifecycle/api/v2/...`, see `spec/`);
  sign-in/session via the native `/api/v1/auth/{login,logout,refresh,me}` (httpOnly
  cookies + `X-Requested-With`). `queries.ts` holds the react-query keys/options.
- `src/app/` — providers, router, auth gate, `IndentiaShell` (header, sidebar,
  launcher, user menu, footer).
- `src/i18n/` — `en` / `nl` message catalogs (`nl` must cover every `en` key).
- `src/mocks/` — msw handlers shared by tests and `VITE_MOCK=1`.
- `spec/` — clean-room behaviour spec and endpoint inventory the UI is built against.

## Backend routes the UI may call

`src/api/backend-routes.json` records, for every method and path the API layer
calls, whether this backend routes it. `scripts/probe-routes.mjs` writes it by
probing a running dev stack. `src/api/served.ts` reads it: a feature whose call
is unserved (501, a 405 or 404 from the router, or the Enterprise Plus refusal)
is hidden, or its page shows "Not available on this server". `pnpm dev:mock` and
the unit tests show every feature, because the mocks serve them all.

`src/api/routes.guard.test.ts` fails when:
- a web call is missing from the manifest;
- an unserved call is not gated by a `served("<METHOD> <path>")` check in the UI;
- a gated name is not a real web call.

Re-probe after adding a call, or after the backend gains or loses a route. Use
a throwaway stack: the probe sends every write the UI can make, with
placeholder names and no body.

```bash
ROUTES_CALLS_OUT=/tmp/web-calls.txt pnpm exec vitest run src/api/routes.guard.test.ts
AK_URL=http://127.0.0.1:8780 AK_TOKEN=$(bash ../compat/dev/token.sh) node scripts/probe-routes.mjs /tmp/web-calls.txt
```
