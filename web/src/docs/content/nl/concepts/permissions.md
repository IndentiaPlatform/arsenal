---
title: Rechten
description: Hoe Arsenal bepaalt wie inhoud mag lezen, uploaden, verwijderen en beheren, op beide backends.
order: 5
---

# Rechten

Arsenal toont en levert alleen wat je mag zien. Zoekresultaten, de lijst met repository's, pakketlijsten en antwoorden op AQL-query's worden allemaal gefilterd op je rechten. Deze pagina legt het model uit; beheerders richten het in onder [Beheer](/docs/administration/index).

## Beheerders

Een beheerder heeft alle rechten op de hele installatie en ziet het onderdeel **Beheer** (compatibiliteitsbackend) of de beheerpagina's in de balk van de native backend. Andere gebruikers die een beheerpagina openen, zien **Alleen voor beheerders**.

## De compatibiliteitsbackend

### Permissies

Een **permissie** is een benoemde regel die gebruikers en groepen acties geeft op resources. Eén permissie kan vier soorten resources dekken:

| Resource | Begrensd door |
|---|---|
| **Repositories** | Repositorysleutels, of `ANY`, `ANY LOCAL` en `ANY REMOTE`, plus padpatronen om op te nemen en uit te sluiten. |
| **Builds** | Patronen op buildnamen. |
| **Release bundles** | Patronen op bundelnamen. |
| **Bestemmingen** | Sites waarnaar release bundles kunnen worden gedistribueerd. |

### Acties

| Actie | Staat toe |
|---|---|
| **Lezen** | Bladeren, zoeken en downloaden. |
| **Annoteren** | Eigenschappen wijzigen. Omvat **Lezen**. |
| **Deployen/cachen** | Uploaden, en de cache van een remote repository vullen. Omvat **Annoteren** en **Lezen**. |
| **Verwijderen/overschrijven** | Bestanden verwijderen en vervangen. Omvat **Deployen/cachen**, **Annoteren** en **Lezen**. |
| **Scanmetadata beheren** | Scangegevens beheren. Omvat **Lezen**. |
| **Beheren** | Elke actie op de resource. |
| **Distribueren** | Release bundles naar een bestemming distribueren (alleen bij bestemmingen). |

Vink je in de permissie-editor een actie aan, dan worden de acties die erin zitten ook aangevinkt.

### Gebruikers, groepen en rollen

- Een **gebruiker** krijgt acties rechtstreeks, of via de **groepen** waar hij lid van is.
- Een **rol** is een benoemde set acties op repository's, builds en release bundles, per omgeving. Globale rollen worden door elk project gedeeld; projectrollen bestaan alleen in hun eigen project.
- Projectleden krijgen hun acties via de rollen die ze in dat project hebben, in de omgevingen die de rol noemt.

### Toegang tot een item controleren

Beheerders kunnen in [Artefacten](/artifacts) in het detailvenster van elk item het tabblad **Effectieve rechten** openen. Dat toont welke permissies een gebruiker of groep toegang geven tot dat item.

## De native backend

Toegang is hier eenvoudiger:

- Elk account heeft een lijst met repositoryrechten. Een recht geeft `read`, `write` of `delete` op één repositorysleutel.
- Een account kan beheerder zijn; dan heeft het toegang tot elke repository.
- De operator beheert accounts en rechten met de opdrachtregeltool van de registry. De webapp toont ze, maar wijzigt ze niet.

Open [Mijn toegang](/profile) om je account, je rol en je rechten per repository te zien. Zonder rechten staat er **Geen repositoryrechten**.

| Recht | Wat je ermee kunt |
|---|---|
| `read` | Zoeken, vrijgegeven bestanden downloaden, de modelcatalogus van die repository lezen. |
| `write` | Bestanden uploaden, evaluatierapporten aan modelversies koppelen. |
| `delete` | Bestanden verwijderen. |

> **Let op:** Op de native backend maakt inloggen via een identiteitsprovider je nooit beheerder. Beheerdersrechten komen van het Arsenal-account waaraan de identiteit is gekoppeld.
