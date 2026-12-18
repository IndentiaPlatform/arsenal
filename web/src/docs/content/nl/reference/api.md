---
title: HTTP-API
description: De HTTP-endpoints van de IndentiaDB-runtime, hoe je je aanmeldt, en wat de foutcodes betekenen.
order: 1
---

# HTTP-API

Deze pagina noemt de endpoints die de IndentiaDB-runtime aanbiedt. De webclient gebruikt dezelfde endpoints. Paden zijn relatief aan je Arsenal-host, bijvoorbeeld `https://registry.example.org`.

> **Let op:** De legacy-backend heeft een veel grotere API, met een OpenAPI-beschrijving als `ENABLE_SWAGGER` aanstaat. Die endpoints bestaan niet op de IndentiaDB-runtime. Een aanroep geeft `404`.

## Aanmelden

| Methode | Hoe | Waar het werkt |
| --- | --- | --- |
| Bearer-sleutel | `Authorization: Bearer name:key` met de accountnaam en de accountsleutel. | Alle paden onder `/api/v1`, `/artifactory` en `/huggingface` die aanmelding vragen. Hugging Face-clients sturen hem mee als je hun token op `name:key` zet. |
| Basic | `Authorization: Basic` met de accountnaam als gebruiker en de accountsleutel als wachtwoord. | Alleen `/v2/`, voor OCI-clients zoals `docker login`. |
| Sessiecookie | `__Host-arsenal-session`, gezet bij het inloggen. Wijzigende verzoeken moeten van dezelfde origin komen. | De webclient, en `/v2/` in de browser. |

Scripts hoeven zelden in te loggen: stuur de bearer-sleutel gewoon bij elk verzoek mee.

```sh
curl -fsS -H "Authorization: Bearer ci-bot:$ARSENAL_KEY" \
  https://registry.example.org/api/v1/me
```

Laat je secretsmanager de sleutel invullen, zodat hij niet in je shellgeschiedenis belandt.

### Sessies

| Endpoint | Doel |
| --- | --- |
| `POST /api/v1/auth/login` | JSON-body `{"username": "...", "password": "..."}` met de accountnaam en accountsleutel. Zet de sessiecookie. Alleen vanaf dezelfde origin. |
| `POST /api/v1/auth/refresh` | Verlengt de sessie, tot 8 uur na het inloggen. |
| `POST /api/v1/auth/logout` | Beëindigt de sessie. Alleen vanaf dezelfde origin. |
| `GET /api/v1/auth/me` | Het ingelogde account: `runtime` (`indentiadb`), `id`, `username`, `is_admin`. |
| `GET /api/v1/me` | De accountnaam, `admin` en de repositoryrechten in `grants`. |

### Single sign-on

| Endpoint | Doel |
| --- | --- |
| `GET /api/v1/auth/sso/providers` | De ingestelde issuer, of een lege lijst. |
| `GET /api/v1/auth/sso/oidc/native/login` | Start het inloggen bij de issuer. |
| `GET /api/v1/auth/sso/oidc/callback` | Waar de issuer de browser terugstuurt. |
| `POST /api/v1/auth/sso/exchange` | Wisselt een eenmalige code in voor een sessie. Vraagt `X-Requested-With: XMLHttpRequest`. |

Zie [OIDC inrichten](/docs/operations/oidc-setup).

## Bestanden

| Endpoint | Doel | Recht |
| --- | --- | --- |
| `GET`, `HEAD /artifactory/{repo}/{path}` | Een bestand downloaden. | read |
| `PUT /artifactory/{repo}/{path}` | Een bestand uploaden. Vraagt `Content-Length` en `X-Checksum-Sha256`. Hoogstens 1 GiB. | write |
| `DELETE /artifactory/{repo}/{path}` | Een bestand verwijderen. Vraagt de huidige checksum in `X-Checksum-Sha256`. | delete |
| `GET /api/v1/repositories/{repo}/download/{path}` | Downloaden, zoals hierboven. | read |
| `PUT /api/v1/repositories/{repo}/artifacts/{path}` | Uploaden, zoals hierboven. | write |

Een upload overschrijft nooit: een tweede upload naar hetzelfde pad geeft `409`. Een nieuw bestand start als niet gescand en is pas te downloaden als het is vrijgegeven. Een verwijdering markeert het pad als verwijderd; daarna kun je een nieuw bestand naar hetzelfde pad uploaden.

```sh
sum=$(sha256sum app.tar.gz | cut -d' ' -f1)
curl -fsS -X PUT -H "Authorization: Bearer ci-bot:$ARSENAL_KEY" \
  -H "X-Checksum-Sha256: $sum" --data-binary @app.tar.gz \
  https://registry.example.org/artifactory/libs/app/1.0/app.tar.gz
```

## Zoeken

| Endpoint | Doel |
| --- | --- |
| `GET /api/v1/search/quick?q=...` | Zoeken op pad of SHA-256. Optioneel `repository` en `limit` (standaard 10, hoogstens 50). Met `repository` staat het antwoord in `items`, zonder in `results`. |
| `GET /artifactory/api/search/artifact?name=...&repos=...` | Zoeken op bestandsnaam. Stuur `X-Result-Detail: info` mee voor bestandsdetails. Geeft `422` als de zoekopdracht meer dan 4096 kandidaten zou doorlopen. |

## Taken en rapporten

Alle taakendpoints vragen een beheerder.

| Endpoint | Doel |
| --- | --- |
| `GET /api/v1/jobs?offset=...` | De wachtrij en historie, 25 per pagina, met een vlag `more`. |
| `POST /api/v1/jobs` | Een taak in de wachtrij zetten. Antwoordt `202` met `{"id": "..."}`. |
| `GET /api/v1/jobs/{id}` | Eén taak met status, pogingen en resultaat. |
| `GET /api/v1/supply-chain` | De gepubliceerde inventarisrevisies. |
| `GET /api/v1/supply-chain/{revision}/{kind}` | Een rapport: `applications`, `licenses`, `rejected`, `rebuilds` of `suppliers`. `issue` beperkt `applications`, `rebuilds` en `suppliers`. |

Een taak heeft een van twee vormen:

```json
{ "kind": "integrity", "repository": "libs", "path": "app/1.0/app.tar.gz", "sha256": "..." }
```

```json
{ "kind": "licenses", "revision": "..." }
```

`kind` is `integrity` of `publish` voor een bestandstaak, of een rapportsoort met een `revision` van 64 tekens en optioneel een `issue`. Zie [Taken](/docs/administration/jobs).

## Containers

| Endpoint | Doel |
| --- | --- |
| `GET /api/v1/containers` | De organisaties, repositories, tags, teams en instellingen die je mag zien. |
| `POST /api/v1/containers` | Eén wijziging, benoemd in `action`, bijvoorbeeld `createRepo`, `tag`, `protect` of `expire`. `createOrg` vraagt een beheerder. |
| `GET /api/v1/containers/manifest?org=...&repo=...&digest=...` | Het manifest van één image. |
| `GET /api/v1/containers/evidence?org=...&repo=...&digest=...` | Inventarisbewijs voor één image. Alleen voor beheerders. |

### OCI-distributie

OCI-clients gebruiken `/v2/`. Repositorynamen zijn `{org}/{repo}`.

| Endpoint | Doel |
| --- | --- |
| `GET /v2/` | Versiecontrole. |
| `GET /v2/_catalog` | Repositories die je mag lezen. Per pagina met `n` en `last`. |
| `GET /v2/{org}/{repo}/tags/list` | Tags. |
| `GET`, `HEAD /v2/{org}/{repo}/manifests/{reference}` | Een manifest op tag of digest. |
| `PUT /v2/{org}/{repo}/manifests/{reference}` | Een manifest pushen, hoogstens 4 MiB. |
| `DELETE /v2/{org}/{repo}/manifests/{tag}` | Een tag verwijderen. Verwijderen op digest kan niet. |
| `GET`, `HEAD /v2/{org}/{repo}/blobs/{digest}` | Een laag of configblob. |
| `POST`, `PATCH`, `PUT /v2/{org}/{repo}/blobs/uploads/...` | Blob-upload, te hervatten met `Content-Range`. Een blob is hoogstens 1 GiB. |
| `GET /v2/{org}/{repo}/referrers/{digest}` | Artefacten die naar een manifest verwijzen. |

Antwoorden bevatten `Docker-Distribution-API-Version: registry/2.0`. Fouten gebruiken de OCI-codes `UNAUTHORIZED`, `DENIED`, `MANIFEST_UNKNOWN`, `CONFLICT` en `DIGEST_INVALID`. Een push boven het quotum van de organisatie geeft `507`. Zie [Containers](/docs/containers/index).

## Modellen

| Endpoint | Doel | Toegang |
| --- | --- | --- |
| `GET /api/v1/models/sources` | Ingestelde importbronnen. | beheerder |
| `POST /api/v1/models/sync` | Een import starten. | beheerder |
| `GET`, `DELETE /api/v1/models/sync/{id}` | Status van een import, of hem afbreken. | beheerder |
| `GET /api/v1/models/catalog/{repo}` | Modelsnapshots in een repository. | read |
| `GET /api/v1/models/snapshots/{id}` | Eén snapshot. `/manifest` geeft het ruwe manifest. | read |
| `POST /api/v1/models/snapshots/{id}/decision` | Een snapshot vrijgeven of intrekken. | beheerder |
| `POST /api/v1/models/snapshots/{id}/evidence` | Bewijs toevoegen. | write |

### Hugging Face-compatibele endpoints

Hugging Face-clients wijzen hun endpoint naar `https://registry.example.org/huggingface/{repo}`. Arsenal biedt de leespaden (`api/models`, `refs`, `revision`, `tree`, `resolve`) en de uploadpaden (`api/repos/create`, `preupload`, `info/lfs/objects/batch`, `commit`). Een commit is hoogstens 32 MiB; grote bestanden gaan via eenmalige upload-URL's onder `/huggingface/{repo}/arsenal-lfs/`. Zie [Modellen](/docs/models/index).

## Health

`GET /health`, `GET /readyz` en `GET /artifactory/api/system/ping` werken zonder inloggen. Zie [Health checks en logs](/docs/operations/health-and-logs).

## Statuscodes

| Code | Betekenis |
| --- | --- |
| `400` | Het verzoek klopt niet of een waarde is ongeldig. |
| `401` | Geen geldige inloggegevens, of de sessie is verlopen. |
| `403` | Ingelogd, maar het account mist het recht, of het verzoek komt niet van dezelfde origin. |
| `404` | Niet gevonden, of niet zichtbaar voor jou. |
| `409` | Conflict: het pad bestaat al, de checksum klopt niet, of het record is intussen gewijzigd. |
| `411` | `Content-Length` ontbreekt. |
| `413` | De body is te groot. |
| `422` | De zoekopdracht of query is te breed. |
| `429` | Te veel aanmeldingen tegelijk bezig. |
| `503` | IndentiaDB is niet bereikbaar. |
| `507` | Het quotum van de organisatie is vol. |

Elk antwoord bevat `Cache-Control: private, no-store` en `X-Content-Type-Options: nosniff`.
