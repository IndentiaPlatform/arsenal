---
title: Uploaden, downloaden en verwijderen
description: Bestanden uploaden met het uploadvenster, bestanden en mappen downloaden, items kopiëren en verplaatsen, verwijderen en terugzetten uit de prullenbak.
order: 2
---

# Uploaden, downloaden en verwijderen

Deze pagina gaat over de browser [Artefacten](/artifacts) op de compatibiliteitsbackend. Voor de native backend zie je [Bestanden op de native backend](/docs/artifacts/native-registry); voor uploads vanuit buildtools zie je [Pakketformaten en clients](/docs/artifacts/package-formats).

## Bestanden uploaden

Voor uploaden heb je het recht **Deployen/cachen** op de repository nodig. Het werkt in **Lokaal**- en **Gefedereerd**-repository's.

1. Open de repository en de map waarin je wilt uploaden.
2. Kies **Uploaden…** in het detailvenster.
3. Controleer in **Uploaden naar** *repository* de **Doelmap**.
4. Stel de opties voor het pakkettype van de repository in, als die er zijn (zie hieronder).
5. Voeg eventueel **Properties** toe: **Property toevoegen**, daarna een naam en de waarden, gescheiden door komma's.
6. Sleep bestanden naar het dropvak, of klik erop om bestanden te kiezen.

Stel eerst het doel en de properties in: elk bestand dat je daarna sleept of kiest, wordt meteen geüpload. Klopt een veld hierboven niet, dan meldt het dropvak **Herstel eerst de velden hierboven voordat je bestanden kiest.**

Elk bestand toont zijn status: **Wachten**, **Uploaden…**, **Geüpload**, **Geüpload (inhoud stond al op de server)** of **Mislukt**. Bij bestanden van 10 KiB en groter vraagt Arsenal eerst aan de server of die dezelfde inhoud al heeft; zo ja, dan wordt het bestand gekoppeld in plaats van opnieuw geüpload.

### Opties per pakkettype

| Optie | Zichtbaar bij | Wat het doet |
|---|---|---|
| **Uploaden met Maven-coördinaten** | Maven, Gradle | Bouwt het pad op uit **Groep-ID**, **Artefact-ID**, **Versie** en **Classifier**. Laat artefact-ID, versie en classifier leeg om ze uit elke bestandsnaam te halen (`naam-1.0[-classifier].jar`). **Een POM maken voor een jar zonder POM** voegt een minimale POM toe. |
| **Indeling voor Ansible-collecties gebruiken** | Ansible | `<namespace>-<naam>-<versie>.tar.gz` komt in `<namespace>/<naam>/<versie>/`. |
| **Indeling voor Chef-cookbooks gebruiken** | Chef | `<naam>-<versie>.tgz` komt in `<naam>/<versie>/`. |
| **Als bundel uploaden** | Elk type | Een zip-archief wordt in de doelmap uitgepakt; het archief zelf wordt niet bewaard. Alleen zip-bestanden worden geaccepteerd. |

## Downloaden

- **Een bestand**: selecteer het en kies **Downloaden** in het detailvenster, of klik er met rechts op en kies **Downloaden**.
- **Een map**: selecteer de map en kies **Downloaden als zip**. Arsenal maakt een zip van de map met alles eronder. Mappen van remote repository's kun je zo niet downloaden.

Voor downloaden heb je het recht **Lezen** nodig. Bij remote repository's haalt de eerste download van een bestand dat nog niet in de cache staat het op bij de upstream.

## Kopiëren en verplaatsen

1. Selecteer het bestand of de map.
2. Kies **Kopiëren…** of **Verplaatsen…** in de werkbalk **Acties**.
3. Kies de **Doelrepository**. Alleen lokale en gefedereerde repository's worden aangeboden; die van hetzelfde pakkettype staan bovenaan.
4. Vul het **Doelpad** in. Een pad mag geen `.`- of `..`-delen bevatten.
5. Vink eventueel **Layout-vertaling onderdrukken** aan om het pad precies zo te houden als je het invult, ook tussen repository's met een andere layout.
6. Vink **Proefrun** aan om de bewerking te controleren zonder iets te veranderen. Het resultaat meldt **Proefrun: er is niets gewijzigd.**
7. Kies **Kopiëren** of **Verplaatsen**.

Mappen worden met alles eronder gekopieerd of verplaatst, inclusief eigenschappen. Verplaatsen kan in lokale en gefedereerde repository's. Kopiëren werkt ook voor een bestand in de cache van een remote repository.

## Verwijderen

1. Selecteer het bestand of de map.
2. Kies **Verwijderen…** en bevestig met **Verwijderen**.

Voor verwijderen heb je het recht **Verwijderen/overschrijven** nodig. Een map wordt met alles eronder verwijderd. Het venster meldt *Dit kan hier niet ongedaan worden gemaakt*: staat de prullenbak aan, dan gaat het item daarheen, anders is het weg.

Twee bijzondere gevallen:

- **Versies verwijderen…** op een map met submappen (bijvoorbeeld een map van een Maven-artefact) laat je de versies aanvinken die weg moeten. Mislukken er een paar, dan staan die in het resultaat.
- **Tag met alle architecturen verwijderen…** op een containertag met images voor meerdere architecturen. Alleen beheerders krijgen deze actie; die verwijdert alle architecturen van de tag.

In een remote repository haalt **Verwijderen…** een bestand alleen uit de cache.

## De prullenbak

Als de prullenbak aanstaat, wachten verwijderde items uit lokale repository's in **Prullenbak**, de laatste bron in de browser. Je ziet de items die je mag lezen.

- **Terugzetten…**: zet het item terug op de **Oorspronkelijke locatie** of op een **Andere locatie** in een lokale of gefedereerde repository. Mappen worden met alles eronder teruggezet.
- **Definitief verwijderen…**: haal het item voorgoed uit de prullenbak.
- **Prullenbak legen…**: alleen voor beheerders, en alleen als de server het ondersteunt.

> **Let op:** De huidige compatibiliteitsbackend stuurt de aanroep om de hele prullenbak te legen niet door, dus **Prullenbak legen…** verschijnt niet. Verwijder items dan een voor een definitief, of laat een opruimrun ze weghalen.
