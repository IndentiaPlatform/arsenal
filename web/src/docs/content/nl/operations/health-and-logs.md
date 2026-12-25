---
title: Health checks en logs
description: De IndentiaDB-runtime controleren, en weten wat hij in zijn logs schrijft.
order: 9
---

# Health checks en logs

## Controles

Alle controles werken zonder inloggen. Roep ze aan op `127.0.0.1` en de API-poort, want de API luistert alleen op loopback.

| Pad | Antwoord | Gebruik |
| --- | --- | --- |
| `/health` | `200` zolang het proces verzoeken afhandelt. Er wordt geen contact gelegd met IndentiaDB. | Liveness. |
| `/readyz` | `200` als IndentiaDB antwoordt en gegevens voor deze tenant heeft; anders `503`. | Readiness, en een controle na het starten of na een upgrade. |
| `/artifactory/api/system/ping` | `200` met de tekst `OK`. | Clients die een ping-endpoint verwachten. |

`/readyz` doet één query op IndentiaDB. Met `ARSENAL_CATALOG` zoekt hij die catalogusrevisie; zonder die variabele zoekt hij minstens één account. Een nieuwe tenant zonder accounts blijft dus op `503` staan tot je het eerste account maakt met `node registry/cli.mjs account admin`.

```sh
curl -fsS http://127.0.0.1:8080/health
curl -fsS http://127.0.0.1:8080/readyz
```

### Container-image

Het legacy container-image `ghcr.io/indentiaplatform/arsenal-backend` heeft een `HEALTHCHECK` die `arsenal healthcheck` draait. Die opdracht haalt `/health` op via de poort uit `BIND_ADDRESS` (standaard 8080). Je kunt ook een volledige URL meegeven, bijvoorbeeld `arsenal healthcheck http://127.0.0.1:8080/readyz`.

## Logs

De IndentiaDB-runtime logt heel weinig. Weet wat je kunt verwachten, dan zoek je niet naar logs die er niet zijn.

| Proces | Uitvoer |
| --- | --- |
| API | Eén regel bij het starten op stderr: `Arsenal IndentiaDB listening on http://127.0.0.1:8080`. Bij een configuratiefout stopt het proces met een melding op stderr. Er zijn geen requestlogs. |
| Worker (`worker`) | `IndentiaDB job processing unavailable, retrying` op stderr als IndentiaDB onbereikbaar is of het verwerken van taken onverwacht mislukt. Hij probeert het elke twee seconden opnieuw. |
| CLI-opdrachten | Resultaten als JSON op stdout; fouten als één regel op stderr met een exitcode die niet nul is. |

Requestlogs komen van je reverse proxy. Wees daar voorzichtig mee:

- Maak paden onder `/huggingface/*/arsenal-lfs/*` onleesbaar. Daarin staan eenmalige uploadtickets.
- Log geen `Authorization`- of `Cookie`-headers.

Taakresultaten en containeractiviteit staan niet in een logbestand. Die bekijk je in de app: **Taken** op `/admin/jobs` en **Gebruikslog** op `/usage-logs`. Zie [Monitoring en audit](/docs/administration/monitoring-and-audit).

> **Let op:** De IndentiaDB-runtime heeft geen metrics-endpoint en geen tracing. Houd hem in de gaten via de controles, de proxylogs en je procesmanager.

## Legacy-backend

De legacy-backend schrijft gestructureerde logs (`LOG_FORMAT`), kan auditevents streamen (`AUDIT_STREAM`) en heeft eigen metrics en readiness-controles. Zie `docs/operations/logging.md` en `docs/operations/health-probes.md` in de repository. Niets daarvan geldt voor de IndentiaDB-runtime.
