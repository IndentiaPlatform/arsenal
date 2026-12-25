---
title: AQL-query's
description: Bevraag items, builds, archiefitems en archieven met AQL, de querytaal voor artefacten, en lees de resultaten als tabel of JSON.
order: 6
---

# AQL-query's

AQL, de querytaal voor artefacten, beantwoordt vragen waar de zoekformulieren niet bij kunnen, zoals "de 50 jars in deze repository die het laatst zijn gewijzigd, met hun grootte". AQL is beschikbaar op de compatibiliteitsbackend.

Open **AQL-query** vanuit de linkerrail (**AQL**), vanaf de pagina [Zoeken](/search), of ga naar [/search/aql](/search/aql).

## Een query uitvoeren

1. Typ een query onder **Query**, of kies een van de **Voorbeelden**: **Items**, **Builds**, **Archiefitems** of **Archieven**.
2. Kies **Uitvoeren**, of druk op **Ctrl+Enter** (**Cmd+Enter** op een Mac).

Boven de editor toont **Domein:** met welk domein de query begint. Staat er *Nog geen bekend domein*, begin de query dan met `items`, `builds`, `entries` of `archives`.

De query staat in het adres van de pagina (`?query=`), zodat je hem als bladwijzer kunt bewaren of delen.

## Opbouw van een query

Een query begint met een domein en `.find(...)` met een JSON-filter. Met `.include()`, `.sort()`, `.offset()` en `.limit()` vorm je het antwoord.

```text
items.find({"repo":"libs-release-local","name":{"$match":"*.jar"}})
  .include("repo","path","name","size","modified")
  .sort({"$desc":["modified"]})
  .limit(50)
```

De ingebouwde voorbeelden:

| Domein | Voorbeeld |
|---|---|
| Items | `items.find({"repo":"libs-release-local","name":{"$match":"*.jar"}}).include("repo","path","name","size","modified").sort({"$desc":["modified"]}).limit(50)` |
| Builds | `builds.find({"name":{"$match":"*"}}).include("name","number","created").sort({"$desc":["created"]}).limit(20)` |
| Archiefitems | `entries.find({"name":{"$match":"*.class"}}).include("name","path").limit(50)` |
| Archieven | `archives.find({"item.repo":"libs-release-local"}).limit(20)` |

Vervang `libs-release-local` door de sleutel van een van je repository's.

## De resultaten lezen

Het antwoord verschijnt onder **Queryresultaten** met het bereik, bijvoorbeeld *Resultaten 1–50 van 312*.

- **Tabel** maakt een kolom per teruggegeven veld. Lijsten met eigenschappen verschijnen als `sleutel=waarde`, andere geneste waarden als compacte JSON.
- **JSON** toont het kale antwoord, met zoomknoppen.

Gebruik `.offset()` en `.limit()` in de query om op de server door grote antwoorden te bladeren.

## Fouten

**De query kon niet worden uitgevoerd** betekent dat de server de query weigerde; de melding van de server staat eronder. **Geen resultaten** betekent dat de query is uitgevoerd maar niets vond wat je mag lezen.

> **Let op:** AQL houdt rekening met je rechten. Resultaten bevatten nooit items die je niet mag lezen, dus twee mensen kunnen op dezelfde query een ander antwoord krijgen.
