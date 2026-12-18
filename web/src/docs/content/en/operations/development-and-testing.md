---
title: Local development and tests
description: Run Arsenal on your own machine and run the checks for the web client, the IndentiaDB runtime and the legacy backend.
order: 10
---

# Local development and tests

All local tooling listens on `127.0.0.1` and uses throwaway data. Never point a test at a live tenant: the tests write, change and delete records.

## Prerequisites

- Node.js and `pnpm` for the web client (in `web/`).
- The Rust toolchain from `rust-toolchain.toml` for the native API.
- OpenSSL 3 or later for the local HTTPS harness.
- A disposable IndentiaDB on loopback for anything that needs a database.
- Access to the private `@indentia/ui` package to install the web client.

## Run the web client

| Command | What it does |
| --- | --- |
| `pnpm dev` | Vite on `http://127.0.0.1:15173`. API paths go to `ARSENAL_BACKEND_URL` (default port 8080). |
| `pnpm dev:mock` | The same, with `VITE_MOCK=1`: built-in fixtures, no backend. |
| `pnpm dev:native` | A full local registry over HTTPS on `https://127.0.0.1:15248` (change it with `LOCAL_UI_PORT`). |
| `pnpm preview` | Serves the production build on port 15173. |

### The native local harness

`pnpm dev:native` runs the production bundle, the real IndentiaDB API, a worker and a test OIDC issuer together. It creates a fresh tenant named `local-` plus a random ID in the IndentiaDB you name in `ARSENAL_TEST_DB`, with seeded accounts and a small model. Sign in with **Sign in with Local demo**.

```sh
cargo build -p arsenal-indentiadb
cd web
pnpm bundle
ARSENAL_TEST_DB=http://127.0.0.1:7001/ pnpm dev:native
```

`ARSENAL_TEST_DB` must be a plain `http://127.0.0.1` address without a path. The harness refuses anything else. Use `ARSENAL_NATIVE_BIN` to point at a binary other than `../target/debug/arsenal-indentiadb`.

## Web client checks

`pnpm check` (the script `web/CHECK.sh`) runs the full gate in order: a frozen install, the requirement index, type checking, lint, the unit tests and a production build.

| Command | Checks |
| --- | --- |
| `pnpm inventory` | That the generated requirement index under `spec/` is up to date with its sources and the route manifests. |
| `pnpm typecheck` | TypeScript, without output. |
| `pnpm lint` | ESLint. |
| `pnpm test` | All Vitest unit tests once. `pnpm test:watch` keeps running. |
| `pnpm test:e2e` | Playwright end-to-end tests. |

One unit test guards the API surface: `src/api/routes.guard.test.ts` fails when the web client calls a path that the route manifest (`src/api/backend-routes.json`) and `src/api/source-routes.json` do not list.

### Browser checks

These scripts use Playwright and loopback fixtures only.

| Command | What it covers | Needs |
| --- | --- | --- |
| `pnpm check:screens` | Every route renders without errors. | A running `pnpm preview`, or `SCREEN_URL`. `SCREEN_REPORT` writes a report. |
| `pnpm check:screens:native` | The same against the native workspace. | `pnpm dev:native` on port 15248, or `SCREEN_URL`. |
| `pnpm check:journeys:native` | Full user journeys on the native workspace. | `LOCAL_UI_PORT=15249 pnpm dev:native` in another terminal. |
| `pnpm check:containers` | The container screens and OCI flows. | The same harness on port 15249. `OCI_SCREENSHOTS` saves screenshots. |
| `pnpm check:native-oidc` | Single sign-on against the native API with two test issuers. | A built `arsenal-indentiadb` and a bundle. |
| `pnpm check:oidc` | Redirects and cookies of a production build, with a simulated issuer. | A bundle. |

`E2E_BROWSER_CHANNEL` picks the browser channel Playwright starts.

> **Note:** `node scripts/probe-routes.mjs` sends real requests, including writes, to every route the web client knows. Only run it against a disposable server, and inject `AK_URL` and `AK_TOKEN` from your secret manager.

## IndentiaDB runtime checks

```sh
cargo test --locked -p arsenal-indentiadb
node --test registry/*.test.mjs
```

The Node tests run offline by default. Set these variables to include more:

| Variable | Adds |
| --- | --- |
| `ARSENAL_TEST_DB` | Integration tests against a disposable IndentiaDB on loopback. They write synthetic data to random tenants. |
| `ARSENAL_NATIVE_BIN` | The cross-runtime test against the compiled Rust binary (absolute path). |
| `ARSENAL_TRIVY_BIN`, `ARSENAL_TRIVY_CACHE` | Real offline scans. |
| `ARSENAL_TEST_AUTH_DB`, `ARSENAL_TENANT`, `ARSENAL_TEST_OTHER_TENANT`, `ARSENAL_TEST_WRITER`, `ARSENAL_TEST_READER`, `ARSENAL_TEST_OTHER` | The tenant isolation test in `registry/graph.test.mjs`, against an IndentiaDB with authentication and tenant scoping turned on. Inject the credentials from your secret manager. |

Throw the test instance away afterwards.

## Legacy compatibility backend tests

The legacy backend has its own test tiers in `TESTING.md`: `cargo nextest run` for unit tests, `#[ignore]`d integration tests against PostgreSQL, and end-to-end tests with native package clients through `./scripts/run-e2e-tests.sh`. They do not test the IndentiaDB runtime.
