---
title: Dingen vinden
description: Gebruik het zoekveld in de kopbalk, het zoekpalet en de zoekpagina om artefacten, pakketten, builds en release bundles te vinden.
order: 3
---

# Dingen vinden

Het zoekveld in de kopbalk is de snelste manier om iets te vinden. Hoe het werkt, hangt af van de backend.

## Zoeken in de kopbalk op de compatibiliteitsbackend

De kopbalk heeft een typekeuze en een zoekveld.

1. Kies in de typekeuze (**Zoeken in**) **Artefacten**, **Pakketten**, **Builds** of **Releasebundels**.
2. Typ een naam in het zoekveld. Gebruik `*` en `?` als jokertekens.
3. Druk op **Enter**. De pagina [Zoeken](/search) opent met de resultaten.

Voor artefacten kun je ook zoeken met een padpatroon binnen één repository: `libs-release-local:com/**/*.jar`. Een los woord zonder jokertekens vindt elke naam waar dat woord in staat.

## Het zoekpalet

Druk overal in de app op **Ctrl K** (**⌘K** op een Mac) om **Zoeken in Arsenal** te openen.

- Met een leeg veld toont het onder **Recent** je recente zoekopdrachten en geopende resultaten. Kies **Recente wissen** om ze te vergeten.
- Typ minstens twee tekens om direct resultaten van elk type te zien, tot vijf per type.
- De eerste regel, **Zoek in … naar “…”**, opent de volledige resultatenpagina voor het type dat in de kopbalk gekozen is.
- Kies met de pijltjestoetsen en open met **Enter**.

Recente zoekopdrachten worden alleen in deze browser bewaard, tot acht stuks.

## De pagina Zoeken

[Zoeken](/search) herhaalt het zoekformulier voor toetsenbord en kleine schermen, en voegt toe:

- een filter **Repository** voor zoeken in artefacten;
- **Uitgebreid zoeken**: op eigenschap, checksum, Maven-coördinaten, datums, archiefbestand of downloads;
- een link naar de pagina **AQL-query**.

De criteria blijven in het adres van de pagina staan, zodat je een zoekopdracht kunt bewaren of delen. Zie [Artefacten zoeken](/docs/artifacts/search) en [AQL-query's](/docs/artifacts/aql) voor de details.

## Snel zoeken op de native backend

De kopbalk van de native backend heeft één veld, **Snel zoeken**, met de hint *Zoek een pad of SHA-256…*. Druk op **Enter** om de pagina [Artefacten](/) te openen met de gevonden bestanden. Op die pagina kun je ook wisselen tussen zoeken op bestandsnaam en zoeken op pad of SHA-256; zie [Bestanden op de native backend](/docs/artifacts/native-registry).

## Bladeren in plaats van zoeken

Weet je de repository al, dan is bladeren vaak sneller:

- [Artefacten](/artifacts) toont elke repository die je mag lezen als mappenstructuur. Filter de lijst op naam, klasse of pakkettype.
- [Pakketten](/packages) zet pakketten op naam met hun nieuwste versie, over alle repository's heen.

Zie [Repository's doorbladeren](/docs/artifacts/browsing).
