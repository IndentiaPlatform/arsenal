---
title: Repository's doorbladeren
description: Gebruik de pagina Artefacten om door repository's en mappen te gaan, items in het detailvenster te bekijken en favorieten bij te houden.
order: 1
---

# Repository's doorbladeren

[Artefacten](/artifacts) is de repositorybrowser van de compatibiliteitsbackend. Links staan alle repository's die je mag lezen, in het midden de inhoud van de huidige map en rechts een detailvenster.

## Een repository vinden

Boven de browser maakt een filterbalk de lijst met repository's kleiner:

- **Repositories filteren**: een deel van de repositorysleutel.
- **Klasse**: **Lokaal**, **Remote**, **Virtueel** of **Gefedereerd**.
- **Pakkettype**: de typen die op deze server voorkomen.

Zolang er een filter actief is, toont de balk bijvoorbeeld *3 van 42 repositories*. **Filters wissen** haalt ze weg. De repository die je aan het bekijken bent, blijft in de lijst staan, ook als het filter hem zou verbergen.

Het **Projectbereik** in de kopbalk beperkt de lijst tot de repository's van één project.

## Door mappen gaan

Klik op een repository en dubbelklik dan op een map om die te openen, of klik er met rechts op en kies **Openen**. De werkbalk van de browser heeft **Terug**, **Vooruit**, **Eén niveau omhoog** en **Vernieuwen**, een klikbaar locatiepad en **Deze map filteren** om de huidige map op naam te filteren. Onder **Weergaven** wissel je tussen **Lijstweergave** en **Rasterweergave**. Grote mappen tonen onderaan **Meer laden**.

Het adres loopt met je mee: `/artifacts/<repository>/<map>/` voor een map, zonder de `/` aan het eind voor een bestand. Je kunt elke locatie als bladwijzer bewaren of delen. De oudere adressen `/repositories/...` werken nog en openen dezelfde plek.

Remote repository's tonen zowel de inhoud in de cache als wat de upstream aanbiedt. Items die nog niet in de cache staan, krijgen **(niet in cache)**.

## Favorieten

Om de map waarin je staat vast te zetten, kies je de ster in de werkbalk van de browser (**Aan favorieten toevoegen**). Om een andere map vast te zetten, klik je er met rechts op en kies je **Aan favorieten toevoegen**. Vastgezette mappen staan onder **Favorieten** in de zijbalk van de browser. Met de ster of het kruisje naast een favoriet (**Uit favorieten verwijderen**) haal je hem weer weg.

> **Let op:** Favorieten worden nergens bewaard, niet op de server en niet in je browser. Ze verdwijnen als je de pagina herlaadt, als een link of de terugknop van de browser je naar een andere map brengt, en na kopiëren, verplaatsen of verwijderen.

## Het detailvenster

Selecteer een item om de details te zien. Het venster begint altijd met het blok **Repository**: **Sleutel**, **Klasse**, **Pakkettype**, **Omschrijving** en, bij remote repository's, **Upstream-URL**. Daaronder staan:

- **Uploaden…** bij lokale en gefedereerde repository's; zie [Uploaden, downloaden en verwijderen](/docs/artifacts/upload-download-delete).
- **Instellen** met de clientconfiguratie voor deze repository; zie [Client instellen](/docs/getting-started/set-me-up).
- De werkbalk **Acties** voor het geselecteerde bestand of de geselecteerde map.
- Tabbladen met de details van het item.
- **Native lijst openen**, die de kale maplijst van de server in een nieuw tabblad opent.

### Tabbladen

| Tabblad | Zichtbaar bij | Inhoud |
|---|---|---|
| **Algemeen** | Elk item | **Naam**, **Pad** met **Pad kopiëren**, **Grootte**, **Aangemaakt**, **Aangemaakt door**, **Laatst gewijzigd**, **Gewijzigd door**, **Mediatype**, **Downloads**, **Laatst gedownload** en **Laatst gedownload door**; **Opgenomen in virtuele repository's**; **Checksums**; bij bestanden in Maven-stijl een **Dependency-declaratie** voor de **Buildtool** die je kiest (Maven, Gradle, Ivy, SBT). |
| **Eigenschappen** | Mappen en opgeslagen bestanden | Zie [Eigenschappen](/docs/artifacts/properties). |
| **PyPI-info**, **Debian-info**, **CRAN-info**, **Chart-info**, **Conda-info** | Bestanden van die formaten | De pakketmetadata die de repository vastlegde toen hij het bestand indexeerde. |
| **Taginfo**, **Lagen**, **Labels**, **Manifestlijst** | Tags van container-images | Zie [Containers](/docs/containers/index). |
| **Effectieve rechten** | Beheerders | Welke permissies een gebruiker of groep toegang geven tot dit item. |
| **Builds** | Opgeslagen bestanden | Builds waarvan de laatste run dit bestand heeft geüpload. |
| **Bewijs** | Opgeslagen bestanden buiten remote caches | Zie [Toeleveringsketen](/docs/supply-chain/index). |

### Checksums

Het blok **Checksums** toont SHA-1, SHA-256 en MD5. **Checksums kloppen** betekent dat de checksum die bij het uploaden is meegestuurd gelijk is aan het opgeslagen bestand; **Checksum wijkt af** betekent dat dat niet zo is. Ontbreekt SHA-256, dan kunnen beheerders **SHA-256 berekenen** kiezen.

## De prullenbak

Als de prullenbak aanstaat, verschijnt **Prullenbak** als laatste bron. Daar staan verwijderde items die je mag lezen, met **Oorspronkelijke locatie**, **Verwijderd** en **Verwijderd door**. Zie [Uploaden, downloaden en verwijderen](/docs/artifacts/upload-download-delete).

## Lege toestanden

| Melding | Betekenis |
|---|---|
| **Nog geen repositories** | Er is geen repository die je mag lezen. Binnen een projectbereik: **Dit project heeft nog geen repositories**. |
| **Geen repositories gevonden** | De filters verbergen alle repository's. |
| **Repository … bestaat niet of is voor jou niet zichtbaar.** | Het adres noemt een repository die je niet mag lezen, of die niet bestaat. |
| **Deze map is leeg** | In deze map staat nog niets. |
