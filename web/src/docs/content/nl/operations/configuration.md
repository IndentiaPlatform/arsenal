---
title: Configuratie
description: Elke omgevingsvariabele van de IndentiaDB-runtime, de worker en de webbuild, met standaardwaarden.
order: 3
---

# Configuratie

De IndentiaDB-runtime configureer je uitsluitend met omgevingsvariabelen. Ze worden bij het starten gelezen; wijzig ze en herstart het proces. Ontbreekt een verplichte waarde of is die ongeldig, dan start de server niet en stopt hij met een foutmelding.

Geef geheimen (tokens, clientgeheimen, sleutels) mee via je secretmanager, bijvoorbeeld `bws run -- ...`. Zet ze nooit in de webbuild, in een gecommit bestand of in een argument op de opdrachtregel.

## Native API

| Variabele | Standaard | Omschrijving |
| --- | --- | --- |
| `ARSENAL_TENANT` | verplicht | Tenantslug: kleine letters, cijfers en koppeltekens, maximaal 63 tekens, niet beginnend met een koppelteken. Alle grafen staan onder `https://id.indentia.ai/sources/{tenant}/arsenal/`. |
| `INDENTIADB_URL` | verplicht | Origin die `/sparql` en `/update` aanbiedt. Moet `https://` zijn, of `http://` op `127.0.0.1` of `[::1]`. Zonder gebruikersgegevens, query of fragment. |
| `INDENTIADB_TOKEN` | verplicht, behalve op loopback | Bearer-token voor IndentiaDB, beperkt tot de tenant. Geheim. |
| `ARSENAL_BLOB_ROOT` | verplicht | Absoluut pad van de privémap voor bestandsbytes en tijdelijke overdrachten. Wordt aangemaakt als hij ontbreekt. |
| `ARSENAL_CATALOG` | niet gezet | Revisie (64 hextekens in kleine letters) van een geïmporteerde catalogus. Laat leeg voor een nieuw register. Gebruik dezelfde waarde voor API, worker en CLI. |
| `ARSENAL_PORT` | `8080` | Poort op `127.0.0.1`. |
| `AK_EXTERNAL_URL` | niet gezet | Publiek HTTPS-origin, eventueel met padprefix, bijvoorbeeld `https://registry.example.org`. Verplicht bij OIDC; wordt gebruikt voor de redirect-URI en het terugkeerpad na het inloggen. |
| `ARSENAL_RUNTIME` | `legacy` | Alleen voor het gecombineerde binary `arsenal`: `indentiadb` kiest de native runtime. |

## OpenID Connect

OIDC staat uit totdat `ARSENAL_OIDC_BINDINGS` is gezet. Is die gezet, dan moeten de verplichte variabelen kloppen, anders start de server niet. Zie [OIDC inrichten](/docs/operations/oidc-setup).

| Variabele | Standaard | Omschrijving |
| --- | --- | --- |
| `ARSENAL_OIDC_BINDINGS` | niet gezet | JSON-object: issuer-URL naar een object van subject naar accountnaam. Moet precies de `OIDC_ISSUER` bevatten. |
| `OIDC_ISSUER` | verplicht | HTTPS-URL van de issuer, zonder query of fragment. |
| `OIDC_CLIENT_ID` | verplicht | Client-ID zoals geregistreerd bij de issuer. |
| `OIDC_CLIENT_SECRET` | niet gezet | Geheim van een vertrouwelijke client. Geheim. |
| `OIDC_PKCE_ENABLED` | niet gezet | Moet `true` zijn voor een publieke client (zonder geheim). De flow gebruikt altijd PKCE S256. |
| `OIDC_TOKEN_AUTH_METHOD` | `client_secret_basic` | Of `client_secret_post`. |
| `OIDC_NAME` | `OpenID Connect` | Naam op de inlogknop en op het scherm Identiteitsproviders. |
| `ARSENAL_OIDC_CA_FILE` | niet gezet | PEM-bundel met extra CA-certificaten voor de issuer. |

## Modellen

Details bij [Modellen](/docs/models/index).

| Variabele | Standaard | Omschrijving |
| --- | --- | --- |
| `ARSENAL_MODEL_SOURCES` | `[]` | JSON-lijst van goedgekeurde bronnen: `name` (hoofdletters, cijfers, underscore), `endpoint` (HTTPS), optioneel `authenticated` en `cdn` (toegestane HTTPS-origins voor redirects). |
| `ARSENAL_MODEL_TOKEN_<NAAM>` | niet gezet | Upstreamtoken voor een `authenticated` bron met die naam. Geheim. |
| `ARSENAL_MODEL_STORAGE` | `filesystem` | `filesystem` bewaart modelbytes in de blobmap; `seaweedfs` gebruikt een S3-bucket. |
| `ARSENAL_SEAWEEDFS_ENDPOINT` | verplicht bij `seaweedfs` | S3-origin zonder bucket of pad. HTTPS, of HTTP op loopback. |
| `ARSENAL_SEAWEEDFS_BUCKET` | verplicht bij `seaweedfs` | Naam van de bucket. |
| `ARSENAL_SEAWEEDFS_ACCESS_KEY` | verplicht bij `seaweedfs` | Geheim. Een waarde die nog met `bws://` begint, wordt geweigerd. |
| `ARSENAL_SEAWEEDFS_SECRET_KEY` | verplicht bij `seaweedfs` | Geheim. |
| `ARSENAL_SEAWEEDFS_REGION` | `us-east-1` | Regio die naar de S3-API gaat. |
| `ARSENAL_MODEL_PUBLIC_URL` | niet gezet | Canoniek publiek origin, zonder `/huggingface`. Verplicht voor uploads vanuit Hugging Face-clients. |

## Worker en operator-CLI

De worker en de CLI gebruiken net als de API `ARSENAL_TENANT`, `INDENTIADB_URL`, `INDENTIADB_TOKEN`, `ARSENAL_BLOB_ROOT` en `ARSENAL_CATALOG`, plus:

| Variabele | Gebruikt door | Omschrijving |
| --- | --- | --- |
| `ARSENAL_ACCOUNT_KEY` | `account admin`, `create`, `rotate`, `restore-admin` | De accountsleutel die wordt ingesteld. Geheim. Alleen voor dat ene commando. |
| `ARSENAL_TRIVY_BIN` | worker | Absoluut pad van het Trivy-programma voor geïmporteerde offline scans. |
| `ARSENAL_TRIVY_CACHE` | worker | Absoluut pad van een gevulde offline Trivy-database. |
| `ARSENAL_SOURCE_URL` | `registry/verify-downloads.mjs` | Origin van de legacy-backend tijdens een migratie. |
| `ARSENAL_SOURCE_TOKEN` | `registry/verify-downloads.mjs` | Leestoken voor de legacy-backend. Geheim. |
| `ARSENAL_MODEL_SCHEDULES` | `registry/model-sync.mjs` | JSON-lijst van geplande modelimports en Git-replicaties. |
| `ARSENAL_MODEL_API` | `registry/model-sync.mjs` | Publiek Arsenal-origin. |
| `ARSENAL_MODEL_CREDENTIAL` | `registry/model-sync.mjs` | `login:sleutel` van een aparte beheerder. Geheim. |
| `ARSENAL_MODEL_GIT_TOKEN_<NAAM>` | `registry/model-sync.mjs` | Token voor een private HTTPS-Git-remote. Geheim. |
| `ARSENAL_MODEL_GIT_USER_<NAAM>` | `registry/model-sync.mjs` | Gebruiker voor die remote, standaard `oauth2`. |

`ARSENAL_PORT` geldt ook voor `node registry/cli.mjs serve`.

## Build van de webclient

Dit zijn instellingen voor het bouwen van de statische bundel, geen runtime-instellingen. `pnpm bundle` zet ze voor een losse installatie op de root.

| Variabele | Waarde bij `pnpm bundle` | Omschrijving |
| --- | --- | --- |
| `ARSENAL_BASE_PATH` | `/` | Basispad waarop de client wordt geserveerd, bijvoorbeeld `/arsenal/`. |
| `VITE_API_BASE` | leeg | Prefix voor API-aanroepen als de API onder een subpad staat. |
| `VITE_STACK` | `0` | `1` bouwt de Stack-variant met aanmelding via de gateway (alleen legacy-backend). |
| `VITE_MOCK` | `0` | `1` draait de browserdemo met testdata. Nooit voor productie. |
| `VITE_SHOW_UNSERVED` | `0` | `1` toont ook schermen waarvan het routemanifest (`src/api/backend-routes.json`) de aanroepen als niet aangeboden markeert. |
| `ARSENAL_BACKEND_URL` | — | Alleen voor de ontwikkelserver: backend waarnaar wordt geproxied, standaard `http://127.0.0.1:8080`. |

> **Let op:** Alles in een `VITE_*`-variabele komt in de publieke JavaScript-bundel terecht. Zet daar nooit een geheim in.

## Legacy-compatibiliteitsbackend

De legacy-backend heeft een eigen, veel grotere set variabelen (database, opslag, scanners, SSO en meer) in `backend/src/config.rs`. Geen daarvan heeft invloed op de IndentiaDB-runtime.
