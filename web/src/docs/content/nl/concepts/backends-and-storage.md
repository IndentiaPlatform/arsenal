---
title: Backends en opslag
description: De twee backends waarop Arsenal draait en, vanuit de gebruiker gezien, waar je bestanden en metadata worden bewaard.
order: 1
---

# Backends en opslag

De webapp van Arsenal draait op een van twee backends. Je beheerder heeft er een gekozen toen de installatie werd opgezet; vanuit de webapp kun je niet wisselen.

## De native backend op IndentiaDB

De native backend bewaart al zijn gegevens in IndentiaDB, een graafdatabase. Hij richt zich op een kleinere set functies met strikte controles:

- generieke bestanden per repository, te vinden op naam, pad of SHA-256;
- container-images (zie [Containers](/docs/containers/index));
- de [modelhub](/docs/models/index);
- rapporten over de toeleveringsketen en taken voor beheerders (zie [Toeleveringsketen](/docs/supply-chain/index)).

### Wat waar staat

| Gegevens | Waar ze staan |
|---|---|
| Accounts, sessies, bestandsgegevens, vrijgavebesluiten, verwijderregistraties, taken, modelversies | Records in IndentiaDB, in de grafen van de tenant van je installatie. |
| Inhoud van bestanden | Een afgeschermde bestandsopslag op de server, aangesproken via SHA-256. Gelijke inhoud wordt per tenant één keer opgeslagen. |
| Modelbestanden | Dezelfde bestandsopslag, of een SeaweedFS-bucket als je operator die heeft ingesteld. |

### Wat dat voor jou betekent

- **Elk bestand wordt herkend aan zijn SHA-256.** Zoeken accepteert een volledige SHA-256, en bij verwijderen wordt erom gevraagd.
- **Nieuwe bestanden worden tegengehouden.** Een upload begint met status `unscanned` en is niet te downloaden tot een operator hem vrijgeeft. Bestanden met status `rejected` worden nooit uitgeleverd.
- **Downloads worden gecontroleerd.** De server vergelijkt de opgeslagen bytes met de vastgelegde SHA-256 voordat hij ze verstuurt.
- **Verwijderen laat een registratie achter.** Een verwijderd pad kan niet stilletjes terugkomen uit een eerdere import. Omdat inhoud gedeeld wordt, haalt het verwijderen van één pad geen bytes weg die een ander pad nog gebruikt.
- **Inventarissen van de toeleveringsketen zijn onveranderlijk.** Elke publicatie krijgt een eigen revisie, afgeleid van de inhoud; eerdere revisies blijven beschikbaar.

## De compatibiliteitsbackend

De compatibiliteitsbackend (ook wel de legacy-backend) biedt het volledige platform: veel pakketformaten, remote en virtuele repository's, builds, release bundles, projecten, AQL en het onderdeel Beheer. Hij bewaart zijn gegevens in PostgreSQL en de inhoud van bestanden in een objectopslag die op inhoud adresseert (een bestandssysteem, S3, Google Cloud Storage of Azure Blob Storage). Ook hier wordt gelijke inhoud één keer opgeslagen.

Niet elke functie van de compatibiliteitsbackend wordt op elke server aangeboden. Biedt de server een aanroep niet aan, dan verbergt de webapp de functie of toont een melding dat die niet beschikbaar is.

## Welke gebruik ik?

| Je ziet | Backend |
|---|---|
| **Platform** en **Beheer** in de linkerbalk, en een startpagina **Overzicht** | Compatibiliteit |
| Eén balk met **Artefacten**, **Modelhub** of **Modelcatalogus**, en **Mijn toegang** | Native |

De beperkingen van elke backend staan in [Bekende beperkingen](/docs/reference/limitations).
