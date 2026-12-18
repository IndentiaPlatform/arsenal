---
title: Zonder internet
description: Wat de IndentiaDB-runtime van het netwerk nodig heeft, en hoe je hem zonder internettoegang draait.
order: 8
---

# Zonder internet

De IndentiaDB-runtime heeft zelf geen internettoegang nodig. Hij praat met IndentiaDB, de lokale blobmap en, alleen als je ze instelt, een OpenID Connect-issuer en modelbronnen.

## Wat zonder netwerk werkt

- **De webclient.** De bundel is statisch. Hij laadt geen lettertypen, scripts of stijlen van een CDN.
- **De API.** Die heeft IndentiaDB en de blobmap nodig. Er is geen PostgreSQL, zoekcluster of message broker.
- **Workers.** Bestandstaken en rapporten lezen alleen IndentiaDB en de blobmap.
- **OCI-clients.** `docker`, `podman` en andere clients pushen en pullen via `/v2/` op je eigen hostnaam.

## Uitgaande verbindingen

| Verbinding | Wanneer | Wat je offline regelt |
| --- | --- | --- |
| IndentiaDB (`INDENTIADB_URL`) | Altijd | Een bereikbaar IndentiaDB-endpoint binnen het afgesloten netwerk. |
| OIDC-issuer (`OIDC_ISSUER`) | Als single sign-on is ingesteld | Een issuer binnen het netwerk. Discovery, sleutels en tokenuitwisseling worden bij het inloggen opgehaald. |
| Modelbronnen (`ARSENAL_MODEL_SOURCES`) | Als je modellen importeert | Een interne Hugging Face-compatibele bron, plus de `cdn`-origins als die downloads doorverwijst. Laat de lijst leeg om imports uit te zetten. |
| SeaweedFS (`ARSENAL_MODEL_STORAGE=seaweedfs`) | Als modelbestanden daar staan | Een intern SeaweedFS S3-endpoint (`ARSENAL_SEAWEEDFS_ENDPOINT`), via HTTPS tenzij op loopback. |

De IndentiaDB-client, de OIDC-client en de modeldownloader negeren proxyvariabelen van het systeem. Uitgaande verzoeken gaan dus direct naar de ingestelde host. Beperk met netwerkregels wat het proces mag bereiken.

> **Let op:** Zonder OIDC-issuer loggen mensen alleen in met een accountsleutel. Single sign-on vraagt een bereikbare issuer.

## Modellen binnenhalen

Zonder route naar een publieke modelhub kun je daar niet uit importeren. Je hebt twee mogelijkheden:

- Draai een interne Hugging Face-compatibele bron en zet die in `ARSENAL_MODEL_SOURCES`.
- Upload modelbestanden met een Hugging Face-client naar een modelrepository in Arsenal (`/huggingface/{repository}/...`). Zie [Modellen](/docs/models/index).

## Kwetsbaarheidsscans

Scantaken die uit de legacy-backend zijn geïmporteerd, draaien Trivy offline. Zet absolute paden in `ARSENAL_TRIVY_BIN` en `ARSENAL_TRIVY_CACHE`, en vul de cache met een actuele offline database voordat je de worker start. De worker draait Trivy met `--offline-scan` en `--skip-db-update`, dus hij downloadt de database nooit. Hoe vers de database is, controleer je zelf.

## Bouwen en bijwerken

Je bouwt Arsenal op een machine die bij de afhankelijkheden kan, en brengt het pakket daarna over. De publieke broncode heeft voor het bouwen ook het private pakket `@indentia/ui` nodig. Controleer aan de andere kant de checksum van het pakket voordat je het installeert (zie [Installatie](/docs/operations/installation)).

## Legacy-backend

Het bestand `docs/air-gapped.md` in de repository beschrijft gebruik zonder verbinding voor de legacy-backend (PostgreSQL, upstream-proxy's en replicatie). Dat geldt niet voor de IndentiaDB-runtime.
