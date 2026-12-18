---
title: Artefacten zoeken
description: Vind artefacten op naam of padpatroon, in gewone taal, en met uitgebreid zoeken op eigenschap, checksum, Maven-coördinaten, datums, archiefbestand of gebruik.
order: 5
---

# Artefacten zoeken

Deze pagina gaat over de pagina [Zoeken](/search) van de compatibiliteitsbackend. Voor het zoekveld in de kopbalk en het palet onder **Ctrl K** zie je [Dingen vinden](/docs/getting-started/finding-things); voor de native backend zie je [Bestanden op de native backend](/docs/artifacts/native-registry).

Elke zoekopdracht geeft alleen terug wat je mag lezen, en houdt rekening met het **Projectbereik** in de kopbalk.

## Zoeken op naam

1. Open [Zoeken](/search), of typ in het zoekveld in de kopbalk met **Artefacten** gekozen.
2. Vul onder **Zoeken naar** een naam in. `*` staat voor willekeurige tekens, `?` voor één teken. Een woord zonder jokertekens vindt elke naam waarin het voorkomt: `core` vindt `core-1.2.jar` en `libcore.so`.
3. Kies eventueel een **Repository**, of laat **In alle repositories zoeken** staan.
4. Kies **Zoeken**.

De resultaten tonen **Naam**, **Pad**, **Repository**, **Grootte** en **Gewijzigd**, 25 per pagina. Per rij kun je het item openen in de repositorybrowser of het downloaden.

## Zoeken op padpatroon

Om op pad te zoeken binnen één repository schrijf je `repository:pad`:

```text
libs-release-local:com/acme/**/*.jar
```

`**` staat voor een willekeurig aantal mappen. Een padpatroon doorzoekt altijd één repository: noem die vóór de dubbele punt, of kies hem in het filter **Repository**. De resultaten van een padpatroon tonen alleen paden; grootte en datums staan in de repositorybrowser.

## Vragen in gewone taal

Bij artefacten biedt **Zoeken op** de keuze **Naam** of **Gewone taal**. Met **Gewone taal** beschrijf je in het Nederlands of Engels wat je zoekt, bijvoorbeeld:

```text
python packages groter dan 10 MB van vorige week
artefacten in repo libs-release zonder downloads
10 grootste jars sinds 1 november
```

Arsenal leest de vraag met vaste regels in je browser; er komt geen taalmodel aan te pas. Het herkent formaat, repository, grootte, datums, uploader, properties, licentie, tags, downloads, volgorde en een maximum aantal resultaten. Andere woorden worden gezocht in namen en paden.

Terwijl je typt, toont **Begrepen als:** hoe de vraag is gelezen. Onder **Voorbeelden:** staan vragen die je met één klik uitvoert. In de resultaten is elk herkend criterium een label; haal je een label weg, dan verdwijnen die woorden uit de vraag.

- **Openen in geavanceerd zoeken** opent dezelfde criteria in het uitgebreide zoeken, als ze in één tabblad passen.
- **Bewerken als AQL-query** opent ze als query in de [AQL-editor](/docs/artifacts/aql).

Zonder maximum in de vraag wordt het aantal resultaten beperkt en meldt de pagina dat. Maak de vraag specifieker om andere resultaten te zien. Als er niets is herkend, meldt de pagina **Vraag niet begrepen**.

## Uitgebreid zoeken

Kies **Uitgebreid zoeken** op de pagina Zoeken om op andere criteria te zoeken. Kies een tabblad onder **Zoeken op**, vul de velden in en zoek. De criteria staan in het adres van de pagina, zodat je de zoekopdracht kunt delen. De labels onder **Criteria:** tonen wat actief is; haal er een weg met het kruisje, of kies **Criteria wissen**.

| Tabblad | Vindt | Velden |
|---|---|---|
| **Eigenschap** | Bestanden en mappen die elke genoemde eigenschap hebben. | Een sleutel en een waarde per eigenschap; **Eigenschap toevoegen** voor meer. Elke sleutel één keer. |
| **Checksum** | Bestanden met een bepaalde checksum. | **Algoritme** (MD5, SHA-1 of SHA-256) en de hexadecimale **Checksum**. Een SHA-1-zoekopdracht toont ook de builds die het bestand gebruikten. Vink **Alleen bestanden waarvan de geüploade checksum niet klopt** aan om bestanden te tonen waarvan de checksum van de client afwijkt van die de server berekende. |
| **Coördinaten** | Artefacten in Maven-stijl. | **Groep**, **Artefact**, **Versie**, **Classifier**. Vul een groep of een artefact in; de andere velden verfijnen de zoekopdracht. Jokertekens zijn toegestaan. |
| **Datums** | Bestanden die in een periode zijn aangemaakt, gewijzigd of het laatst gedownload. | **Datum** (**Aangemaakt**, **Gewijzigd** of **Laatst gedownload**), **Van** en **Tot en met**. |
| **Archiefbestand** | Archieven die een bepaald bestand bevatten. | **Naam in het archief**, bijvoorbeeld `*Main.class`. Zoekt in jar-, war- en zip-archieven. |
| **Gebruik** | Bestanden die sinds een datum niemand heeft gedownload. | **Niet gedownload sinds**. Bestanden die nooit zijn gedownload, tellen mee. |

Uitgebreid zoeken kun je met het filter **Repository** tot één repository beperken.

## Andere dingen zoeken

Dezelfde pagina zoekt ook in **Pakketten**, **Builds** en **Releasebundels**: kies het type onder **Zoeken in**. De resultaten linken naar de pagina van het pakket, de build of de releasebundel.

## Als er geen resultaten zijn

| Melding | Wat het betekent |
|---|---|
| **Niets in Artefacten komt overeen met “…”.** | Geen bestand dat je mag lezen past. Probeer jokertekens, of een andere repository. |
| **Geen repository om te doorzoeken** | Het projectbereik heeft geen repository's, of de gekozen repository hoort niet bij het project. Kies een ander project of een andere repository. |
| **Een padpatroon doorzoekt één repository: …** | Je gebruikte een padpatroon zonder een repository te noemen. |

Voor vragen die deze formulieren niet kunnen beantwoorden, schrijf je een [AQL-query](/docs/artifacts/aql).
