---
title: Monitoring en audit
description: Hoe je controleert of Arsenal gezond is en waar activiteit wordt vastgelegd, op beide runtimes.
order: 6
---

# Monitoring en audit

## Op de IndentiaDB-runtime

De native runtime heeft geen monitoringdashboard in de webclient. Je bewaakt hem van buitenaf met de healthroutes en de logs van je reverse proxy, en je leest activiteit uit de records die hij bijhoudt.

### Healthroutes

| Route | Aanmelding | Antwoord |
| --- | --- | --- |
| `GET /health` | Geen | `200` zolang het proces draait (liveness). |
| `GET /readyz` | Geen | `200` als IndentiaDB antwoordt en de catalogusmarkering of minstens één account aanwezig is, anders `503` (readiness). |
| `GET /artifactory/api/system/ping` | Geen | `OK` als platte tekst. De inlogpagina gebruikt dit om te tonen of de service bereikbaar is. |

Meer details staan bij [Health checks en logs](/docs/operations/health-and-logs).

### Waar activiteit wordt vastgelegd

| Wat | Waar je kijkt |
| --- | --- |
| Achtergrondwerk | [Taken](/docs/administration/jobs): elke taak met status, pogingen en resultaat. |
| Gebeurtenissen in het containerregister | **Gebruikslog** op `/usage-logs`: push, pull, tags en wijzigingen van instellingen per organisatie, te filteren op actie en UTC-periode en te exporteren als `arsenal-usage.json`. De pagina bevat de laatste 2.000 gebeurtenissen per organisatie. Zie [Containers](/docs/containers/index). |
| Taghistorie van containers | De taghistorie van elke containerrepository, met account en tijd. |
| Besluiten over modellen | Vrijgeven en intrekken van modelsnapshots, zie [Modellen](/docs/models/index). |
| HTTP-verzoeken | Het accesslog van je reverse proxy. De native server logt zelf geen verzoeken. |

> **Let op:** Op deze runtime is er geen algemeen auditspoor voor uploads, downloads, aanmeldingen of accountwijzigingen, en geen auditexport naar een SIEM. Accountwijzigingen doe je met de operator-CLI; bewaar de uitvoer of het auditlog van je secretmanager als je een vastlegging nodig hebt.

## Op de legacy-compatibiliteitsbackend

De legacy-backend heeft deze schermen in de sectie **Beheer**, in de zijbalkgroep die ook **Beheer** heet:

| Scherm | Route | Wat het laat zien |
| --- | --- | --- |
| **Dashboard** | `/admin/monitoring/dashboard` | Requests per minuut, foutpercentage, p95-latency, downloads, uploads, mislukte aanmeldingen, scans, opslag tegenover de quota, de databasepool en de scanwachtrij, met grafieken van de laatste 24 uur. Vernieuwt elke 30 seconden. |
| **Overdrachten** | `/admin/monitoring/transfers` | Wat deze instantie naar haar peers stuurt en van ze ontvangt: de instanties met de snelheid per richting, elke lopende overdracht met voortgang en resterende tijd, de snelheid over de laatste 15 minuten, en wat wacht, mislukt of aangekomen is. Vernieuwt elke 2 seconden. |
| **Monitoring** | `/admin/monitoring` | Opent **Federatiestatus**: hoe elke gefedereerde repository synchroon blijft met zijn leden, met achterstand en mislukte binaire taken. |
| **Servicestatus** | `/admin/monitoring/services` | Of het platform draait en gereed is, en de staat van elke service op elke node. |
| **Opslag** | `/admin/monitoring/storage` | Binaries, gebruik van de bestandsopslag en de ruimte die elke repository inneemt. |
| **Systeemlogs** | `/admin/monitoring/logs` | Een logbestand van een servernode volgen terwijl het wordt geschreven. |
| **Supportbundels** | `/admin/monitoring/support` | Archieven met configuratie, systeeminformatie, logs en een thread dump maken en downloaden. |

Het **Dashboard** bewaart zijn geschiedenis van 24 uur in het geheugen van elke server: na een herstart begint die leeg, en je ziet alleen het verkeer van de server waarmee je verbonden bent. Voor langere periodes of meerdere servers samen laat je Prometheus `/metrics` scrapen en importeer je het Grafana-dashboard uit `deploy/grafana/arsenal-overview.json`; zie `docs/operations/metrics.md` in de repository.

**Systeemlogs** en **Supportbundels** verschijnen alleen als de server de bijbehorende endpoints aanbiedt.

De legacy-backend legt auditacties vast in zijn database (`GET /api/v1/admin/audit`) en kan ze ook als gestructureerde records naar stdout schrijven voor een SIEM. Zet daarvoor `AUDIT_STREAM=stdout`, en `LOG_FORMAT=json` voor gestructureerde diagnostiek. De webclient heeft geen auditscherm.
