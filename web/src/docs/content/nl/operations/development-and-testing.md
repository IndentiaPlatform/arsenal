---
title: Lokale ontwikkeling en tests
description: Arsenal op je eigen machine draaien, en de controles voor de webclient, de IndentiaDB-runtime en de legacy-backend uitvoeren.
order: 10
---

# Lokale ontwikkeling en tests

Alle lokale hulpmiddelen luisteren op `127.0.0.1` en gebruiken wegwerpdata. Richt een test nooit op een echte tenant: de tests schrijven, wijzigen en verwijderen records.

## Vereisten

- Node.js en `pnpm` voor de webclient (in `web/`).
- De Rust-toolchain uit `rust-toolchain.toml` voor de native API.
- OpenSSL 3 of nieuwer voor de lokale HTTPS-omgeving.
- Een wegwerp-IndentiaDB op loopback voor alles wat een database nodig heeft.
- Toegang tot het private pakket `@indentia/ui` om de webclient te installeren.

## De webclient draaien

| Opdracht | Wat hij doet |
| --- | --- |
| `pnpm dev` | Vite op `http://127.0.0.1:15173`. API-paden gaan naar `ARSENAL_BACKEND_URL` (standaard poort 8080). |
| `pnpm dev:mock` | Hetzelfde, met `VITE_MOCK=1`: ingebouwde testdata, geen backend. |
| `pnpm dev:native` | Een volledig lokaal register via HTTPS op `https://127.0.0.1:15248` (aan te passen met `LOCAL_UI_PORT`). |
| `pnpm preview` | Serveert de productiebuild op poort 15173. |

### De lokale native omgeving

`pnpm dev:native` draait de productiebundel, de echte IndentiaDB-API, een worker en een test-OIDC-issuer samen. Hij maakt een nieuwe tenant met de naam `local-` plus een willekeurige ID in de IndentiaDB die je opgeeft in `ARSENAL_TEST_DB`, met vooraf aangemaakte accounts en een klein model. Log in met **Inloggen met Local demo**.

```sh
cargo build -p arsenal-indentiadb
cd web
pnpm bundle
ARSENAL_TEST_DB=http://127.0.0.1:7001/ pnpm dev:native
```

`ARSENAL_TEST_DB` moet een kaal `http://127.0.0.1`-adres zonder pad zijn. Al het andere weigert de omgeving. Met `ARSENAL_NATIVE_BIN` wijs je een ander binary aan dan `../target/debug/arsenal-indentiadb`.

## Controles voor de webclient

`pnpm check` (het script `web/CHECK.sh`) draait alle controles op volgorde: een bevroren installatie, de eisenindex, typecontrole, lint, de unittests en een productiebuild.

| Opdracht | Controleert |
| --- | --- |
| `pnpm inventory` | Of de gegenereerde eisenindex onder `spec/` klopt met de bronnen en de routemanifesten. |
| `pnpm typecheck` | TypeScript, zonder uitvoer. |
| `pnpm lint` | ESLint. |
| `pnpm test` | Alle Vitest-unittests één keer. `pnpm test:watch` blijft draaien. |
| `pnpm test:e2e` | End-to-endtests met Playwright. |

Eén unittest bewaakt de API: `src/api/routes.guard.test.ts` faalt als de webclient een pad aanroept dat niet in het routemanifest (`src/api/backend-routes.json`) en `src/api/source-routes.json` staat.

### Browsercontroles

Deze scripts gebruiken Playwright en alleen testdata op loopback.

| Opdracht | Wat het dekt | Nodig |
| --- | --- | --- |
| `pnpm check:screens` | Elke route rendert zonder fouten. | Een draaiende `pnpm preview`, of `SCREEN_URL`. `SCREEN_REPORT` schrijft een rapport. |
| `pnpm check:screens:native` | Hetzelfde voor de native werkruimte. | `pnpm dev:native` op poort 15248, of `SCREEN_URL`. |
| `pnpm check:journeys:native` | Volledige gebruikerstrajecten in de native werkruimte. | `LOCAL_UI_PORT=15249 pnpm dev:native` in een andere terminal. |
| `pnpm check:containers` | De containerschermen en OCI-flows. | Dezelfde omgeving op poort 15249. `OCI_SCREENSHOTS` bewaart schermafbeeldingen. |
| `pnpm check:native-oidc` | Single sign-on op de native API met twee testissuers. | Een gebouwde `arsenal-indentiadb` en een bundel. |
| `pnpm check:oidc` | Doorverwijzingen en cookies van een productiebuild, met een nagebootste issuer. | Een bundel. |

`E2E_BROWSER_CHANNEL` kiest het browserkanaal dat Playwright start.

> **Let op:** `node scripts/probe-routes.mjs` stuurt echte verzoeken, ook schrijfacties, naar elke route die de webclient kent. Draai het alleen tegen een wegwerpserver en geef `AK_URL` en `AK_TOKEN` mee via je secretsmanager.

## Controles voor de IndentiaDB-runtime

```sh
cargo test --locked -p arsenal-indentiadb
node --test registry/*.test.mjs
```

De Node-tests draaien standaard offline. Met deze variabelen test je meer:

| Variabele | Voegt toe |
| --- | --- |
| `ARSENAL_TEST_DB` | Integratietests tegen een wegwerp-IndentiaDB op loopback. Ze schrijven synthetische data naar willekeurige tenants. |
| `ARSENAL_NATIVE_BIN` | De test over beide runtimes heen, tegen het gecompileerde Rust-binary (absoluut pad). |
| `ARSENAL_TRIVY_BIN`, `ARSENAL_TRIVY_CACHE` | Echte offline scans. |
| `ARSENAL_TEST_AUTH_DB`, `ARSENAL_TENANT`, `ARSENAL_TEST_OTHER_TENANT`, `ARSENAL_TEST_WRITER`, `ARSENAL_TEST_READER`, `ARSENAL_TEST_OTHER` | De test op tenantscheiding in `registry/graph.test.mjs`, tegen een IndentiaDB met authenticatie en tenantafbakening aan. Geef de inloggegevens mee via je secretsmanager. |

Gooi de testinstantie daarna weg.

## Tests van de legacy-backend

De legacy-backend heeft eigen testniveaus in `TESTING.md`: `cargo nextest run` voor unittests, `#[ignore]`-integratietests tegen PostgreSQL, en end-to-endtests met echte pakketclients via `./scripts/run-e2e-tests.sh`. Die testen de IndentiaDB-runtime niet.
