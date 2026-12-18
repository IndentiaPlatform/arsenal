---
title: Taken
description: Integriteitscontroles, het publiceren van inventarissen en rapporten in de wachtrij zetten, en hun status volgen op de pagina Taken.
order: 5
---

# Taken

De pagina **Taken** op `/admin/jobs` toont het achtergrondwerk van de IndentiaDB-runtime en laat beheerders nieuw werk indienen. Alleen beheerders hebben toegang. Op de legacy-backend bestaat deze pagina niet in deze vorm.

## Wie de taken uitvoert

De API legt een taak alleen vast. Een apart **worker**-proces pakt hem op:

```sh
bws run -- node registry/cli.mjs worker
```

Draai minstens één worker met dezelfde tenant, catalogusrevisie, IndentiaDB-endpoint en blobmap als de API. Zonder worker blijven taken op `pending` staan. Met `node registry/cli.mjs work` verwerkt de worker één taak en stopt dan. Zie [Installatie](/docs/operations/installation).

## Een bestandstaak indienen

De kaart **Bestandstaak** vraagt om **Repository**, **Pad** en **SHA-256** (64 hexadecimale tekens in kleine letters). Er zijn twee knoppen:

| Knop | Soort taak | Wat er gebeurt |
| --- | --- | --- |
| **Integriteit controleren** | `integrity` | De worker leest het huidige bestand en controleert grootte en SHA-256. Het resultaat toont **Integriteit bevestigd** of **Integriteitscontrole mislukt**. |
| **Inventaris publiceren** | `publish` | De worker leest een vrijgegeven JSON-inventaris van maximaal 16 MiB, controleert die en publiceert hem als onveranderlijke graaf van de toeleveringsketen. Het resultaat bevat de nieuwe revisie. |

> **Let op:** Een integriteitscontrole geeft een bestand nooit vrij. Publiceer alleen een vrijgegeven inventaris; de taak weigert al het andere.

Op de pagina **Artefacten** zien beheerders bij elk bestand een knop **Taak**. Die opent deze pagina met repository, pad en digest al ingevuld.

## Een rapport in de wachtrij zetten

Rapporten over de toeleveringsketen kun je direct draaien of als taak. Kies op **Toeleveringsketen** (`/admin/supply-chain`) een inventarisrevisie en een rapport, en klik **In wachtrij**. Je komt dan op deze pagina terecht met de nieuwe taak geopend. De rapporten en hun kolommen staan bij [Toeleveringsketen](/docs/supply-chain/index).

Een resultaat in de wachtrij is maximaal 256 KiB. Gebruik voor grotere resultaten **Rapport tonen** op de pagina Toeleveringsketen.

## Een taak volgen

**Wachtrij en historie** toont taken per 25, met **ID**, **Type**, **Status** en **Gestart**. Blader met **Vorige** en **Volgende**. Zolang er een taak op `pending` of `running` staat, ververst de lijst om de paar seconden; met **Vernieuwen** laad je hem zelf opnieuw.

Klik op een ID, of vul een **Taak-ID** in en kies **Taak openen**, voor de **Taakdetails**: status, **Pogingen**, de velden van de taak en het **Resultaat** als JSON. Je kunt een directe link delen: `/admin/jobs?id=<taak-id>`.

### Statussen

| Status | Betekenis |
| --- | --- |
| `pending` | Wacht op een worker. |
| `running` | Opgepakt door een worker, met een lease van twee minuten. Valt de worker uit, dan neemt een andere het na afloop van de lease over. |
| `completed` | Klaar. Bekijk het resultaat: een integriteitstaak kan klaar zijn met `verified: false`. |
| `failed` | Mislukt na de laatste poging. Een taak krijgt maximaal drie pogingen. |
| `review` | Vraagt om een mens, bijvoorbeeld een geïmporteerde scan die geen pakketten vond of niet kon draaien. |
| `archived` | Een alleen-lezen verwijzing naar een taak uit de historie van de legacy-backend. |

## Geïmporteerde taken

Bij een migratie vanaf de legacy-backend kun je scanwachtrijen en taakhistorie importeren met `stage-scans` en `stage-history`. Ondersteunde offline kwetsbaarheidsscans draaien op de worker als `ARSENAL_TRIVY_BIN` en `ARSENAL_TRIVY_CACHE` zijn ingesteld; wat de worker niet kan uitvoeren, blijft staan als `review`. Zie [Upgrades en migratie](/docs/operations/upgrades).
