---
title: Architectuur
description: Wat waar draait in een Arsenal-installatie op IndentiaDB, en welke weg een verzoek aflegt.
order: 1
---

# Architectuur

## Overzicht

```text
 browser, docker, huggingface_hub, curl
                  |
                HTTPS
                  |
   reverse proxy (TLS, statische webclient, verzoeklimieten)
        |                                   |
  index.html + assets/              /api, /artifactory, /v2, /huggingface
                                            |
                              arsenal-indentiadb op 127.0.0.1:8080
                               |            |              |
                     IndentiaDB SPARQL   blobmap         SeaweedFS (optioneel,
                     /sparql, /update    op lokale schijf alleen modelbestanden)
                               |
                 node registry/cli.mjs worker (taken)
                 node registry/cli.mjs (operator-CLI)
```

## Onderdelen

### Webclient

Een React-single-page-applicatie, gebouwd tot statische bestanden. Dezelfde build werkt met beide runtimes: na het inloggen roept hij `GET /api/v1/auth/me` aan, en bevat het antwoord `"runtime": "indentiadb"`, dan toont hij de native werkruimte. Er is geen server-side rendering, geen Node.js-proces en geen externe CDN nodig.

### Native API

Het Rust-binary `arsenal-indentiadb` (crate `backend/indentiadb`). Het:

- luistert **alleen op loopback** (`127.0.0.1`), poort `ARSENAL_PORT` (standaard `8080`);
- houdt zelf geen toestand bij, behalve lopende OIDC-aanmeldingen in het geheugen;
- leest bij elk verzoek het account van de aanroeper uit IndentiaDB;
- streamt uploads en downloads en controleert de SHA-256 van elk bestand;
- synchroniseert modellen uit ingestelde bronnen op de achtergrond, maximaal drie tegelijk;
- zet `Cache-Control: private, no-store` en `X-Content-Type-Options: nosniff` op elk antwoord.

Dezelfde service zit ook in het gecombineerde binary `arsenal`. Met `ARSENAL_RUNTIME=indentiadb` kies je hem, nog voordat er legacy-configuratie wordt geladen. Het gecombineerde binary valt nooit terug op de legacy-backend als IndentiaDB onbereikbaar is.

### Worker en operator-CLI

`registry/cli.mjs` vraagt Node.js 22 of nieuwer. `worker` claimt taken uit de wachtrij in IndentiaDB met een lease van twee minuten en schrijft de resultaten terug. Hetzelfde script is het beheerdersgereedschap voor accounts, besluiten over bestanden, het publiceren van snapshots en migratie-imports. Meerdere workers mogen naast elkaar draaien.

### IndentiaDB

De API en de worker praten via HTTP met IndentiaDB: `POST /sparql` voor queries en `POST /update` voor wijzigingen. Alle data van een installatie staat in named graphs onder:

```text
https://id.indentia.ai/sources/{tenant}/arsenal/
```

Elk record heeft een versie. Schrijfacties gelden alleen voor de versie die gelezen is, zodat twee schrijvers elkaar nooit ongemerkt overschrijven; de verliezer krijgt `409 Conflict`.

### Opslag

| Data | Locatie |
| --- | --- |
| Bytes van bestanden en containers | `ARSENAL_BLOB_ROOT/{tenant}/{eerste twee hextekens}/{sha256}` |
| Hervatbare containeruploads | `ARSENAL_BLOB_ROOT/{tenant}/oci-staging/` |
| Modelbestanden | De blobmap, of een SeaweedFS-bucket bij `ARSENAL_MODEL_STORAGE=seaweedfs` |
| Al het andere | IndentiaDB |

## Aanmeldroutes

| Aanroeper | Inloggegevens | Gecontroleerd via |
| --- | --- | --- |
| Browser | Cookie `__Host-arsenal-session`, 15 minuten, te verlengen tot 8 uur | Sessierecord in IndentiaDB, gebonden aan de accountversie |
| Scripts en CI | `Authorization: Bearer NAAM:SLEUTEL` | Sleutelverifier op het account |
| OCI-clients | HTTP Basic `NAAM:SLEUTEL`, of de sessiecookie | Dezelfde verifier |
| OIDC-aanmelding | Eén issuer, subject gekoppeld aan een bestaand account | Zie [OIDC inrichten](/docs/operations/oidc-setup) |

Verzoeken met een cookie worden geweigerd als `Sec-Fetch-Site` cross-site is of als `Origin` niet gelijk is aan `https://` plus de `Host` van het verzoek. Daarom moet Arsenal achter een HTTPS-voorkant op hetzelfde origin draaien. Zie [TLS en reverse proxy](/docs/operations/tls-and-reverse-proxy).

## De legacy-compatibiliteitsbackend

De oudere backend (`backend/src`) heeft een andere architectuur: PostgreSQL als bron van waarheid, OpenSearch voor zoeken, de scanners Trivy, Grype en OpenSCAP, veel pakketformaten en een gRPC-API. De Docker Compose-bestanden (`docker-compose.yml` en verwanten) rollen die stack uit, niet de IndentiaDB-runtime. Het is nog steeds de standaardmodus van het gecombineerde binary `arsenal`. `ARCHITECTURE.md` in de repository beschrijft hem.
