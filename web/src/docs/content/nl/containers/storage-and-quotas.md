---
title: Opslag en quota
description: Hoe Arsenal containeropslag telt, hoe het quotum van een organisatie werkt en waarom tags verwijderen geen ruimte vrijmaakt.
order: 10
---

# Opslag en quota

Containerinhoud wordt op digest opgeslagen op één opslaglocatie van de Arsenal-server. Elke laag, config en elk manifest staat er één keer, hoeveel tags, repositories of organisaties het ook gebruiken.

## Hoe het gebruik wordt geteld

- **Repositoryopslag** is de totale grootte van alle lagen, configs en manifesten in de repository, met of zonder tag.
- **Organisatieopslag** is de totale grootte van alle verschillende inhoud in de repositories van de organisatie. Inhoud die twee repositories delen, bijvoorbeeld na kopiëren of spiegelen, telt één keer.
- Gearchiveerde repositories en images zonder tag tellen volledig mee.

Eigenaren zien de opslag en het quotum van de organisatie op [Organisaties](/organizations) en in **Instellingen** van de organisatie. Elke repositorylijst toont de opslag per repository.

## Een quotum instellen

1. Open de organisatie en kies **Instellingen**.
2. Vul het **Opslagquotum in MiB** in. `0` betekent geen grens.
3. Kies **Opslaan**.

Het quotum geldt voor alles wat de organisatie opslaat, ook gearchiveerde repositories en images zonder tag.

## Als het quotum vol is

Arsenal controleert het quotum bij elke wijziging in de organisatie. Zodra het gebruik boven het quotum zou komen:

- mislukken pushes met `507` en toont de webapp "Opslagquotum overschreden.",
- wordt één laag die groter is dan het hele quotum al tijdens het uploaden geweigerd met `413`,
- worden ook andere wijzigingen in de organisatie geweigerd met dezelfde melding.

Pullen blijft werken.

Een quotum lager dan het huidige gebruik kun je niet instellen; het opslaan wordt geweigerd.

> **Waarschuwing:** Tags verwijderen, opschonen en archiveren verlagen het gebruik niet. Is een organisatie vol, dan moet een eigenaar of systeembeheerder het quotum verhogen.

## Retentie verwijdert tags, geen gegevens

Retentie (**Aantal recente tags bewaren**), vervaldatums en het verwijderen van tags halen alleen tags weg. De images en lagen blijven in de repository:

- je kunt ze nog op digest pullen,
- ze tellen nog mee voor de opslag,
- ze staan nog op het tabblad **Images**.

Arsenal heeft geen garbage collection voor containerinhoud, en een image of laag verwijderen kan niet. Houd daar rekening mee bij het bepalen van quota.

## Andere grenzen

| Onderdeel | Grens |
| --- | --- |
| Eén laag of blob | 1 GiB |
| Eén manifest | 4 MiB |
| Bronbestand voor een build | 32 MiB |
| Metadata van één organisatie (repositories, tags, historie, builds) | 8 MiB |

De metadata bevat de volledige taghistorie en de buildlogs van elke repository. Een heel drukke organisatie kan die grens bereiken; wijzigingen worden dan geweigerd met `413`. Werk verdelen over meerdere organisaties voorkomt dat.
