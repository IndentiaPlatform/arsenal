---
title: Eigenschappen
description: Sleutel/waarde-eigenschappen op bestanden en mappen toevoegen, wijzigen en verwijderen, en ze gebruiken bij zoeken.
order: 3
---

# Eigenschappen

Eigenschappen (properties) zijn sleutel/waarde-paren op een bestand of map, zoals `build.name = payments` of `release.approved = true`. Een sleutel kan meerdere waarden hebben. Arsenal zet sommige eigenschappen zelf als het een bestand indexeert (bijvoorbeeld `npm.name` of `docker.manifest`); je kunt er ook zelf toevoegen.

Eigenschappen bestaan op de compatibiliteitsbackend. De native backend heeft geen eigenschappen.

## Eigenschappen bekijken

1. Selecteer een bestand of map in [Artefacten](/artifacts).
2. Open het tabblad **Eigenschappen** in het detailvenster.

Het tabblad toont elke **Naam** met de **Waarden**. Zonder eigenschappen staat er **Er staan geen eigenschappen op dit item.**

## Een eigenschap toevoegen of wijzigen

Je hebt het recht **Annoteren** op de repository nodig.

1. Kies op het tabblad **Eigenschappen** **Eigenschap toevoegen**, of de potloodknop naast een bestaande eigenschap (de tooltip toont de naam met *wijzigen*).
2. Vul de **Naam** in. Een naam mag geen spaties en geen backtick bevatten, en geen van deze tekens: `(` `)` `[` `]` `{` `}` `*` `+` `^` `$` `/` `~` `!` `@` `#` `%` `&` `<` `>` `;` `=` `,` `|` `\`.
3. Vul de **Waarden** in, gescheiden door komma's.
4. Vink op een map **Ook toepassen op alles onder deze map** aan om de eigenschap op elk item eronder te zetten.
5. Kies **Opslaan**.

## Een eigenschap verwijderen

Kies de prullenbakknop naast de eigenschap (de tooltip toont de naam met *verwijderen*) en bevestig met **Verwijderen**. Vink op een map **Ook toepassen op alles onder deze map** aan om de eigenschap ook van elk item eronder te halen; anders verdwijnt hij alleen van de map zelf.

## Eigenschappen in een virtuele repository

Items die je via een virtuele repository bekijkt, tonen hun eigenschappen alleen-lezen: *Eigenschappen van items in een virtuele repository zijn hier alleen-lezen; wijzig ze in de repository waarin het item staat.*

## Eigenschappen zetten bij uploaden

Het venster **Uploaden…** heeft een blok **Properties**. Wat je daar invult, wordt op elk bestand gezet dat je in dat venster uploadt. Zie [Uploaden, downloaden en verwijderen](/docs/artifacts/upload-download-delete).

## Zoeken op eigenschap

Gebruik **Uitgebreid zoeken** op de pagina [Zoeken](/search), tabblad **Eigenschap**: bestanden en mappen moeten elke genoemde eigenschap hebben (sleutel = waarde). Zie [Artefacten zoeken](/docs/artifacts/search). In AQL zijn eigenschappen beschikbaar in queries met `items.find(...)`; zie [AQL-query's](/docs/artifacts/aql).
