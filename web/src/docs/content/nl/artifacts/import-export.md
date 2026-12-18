---
title: Importeren en exporteren
description: Inhoud van een map op de server in Arsenal importeren, en wat er beschikbaar is om die te exporteren.
order: 8
---

# Importeren en exporteren

**Repository's importeren en exporteren** (`/admin/import-export/repositories`, onder **Beheer**) kopieert inhoud van repository's tussen Arsenal en een map op de server. Het is bedoeld voor beheerders op de compatibiliteitsbackend. De native backend heeft geen scherm voor importeren of exporteren.

> **Let op:** Elk pad op dit scherm is een map op de Arsenal-server, niet op je eigen computer. Iemand met toegang tot de server moet de bestanden daar eerst neerzetten, of ze achteraf ophalen.

## Importeren in repository's

1. Open het tabblad **Importeren**.
2. Vul bij **Importeren uit map** een absolute map op de server in, bijvoorbeeld een eerdere export. Paden met `..` worden geweigerd.
3. Kies bij **Importeren in** één repository of **Alle repository's**.
   - Eén repository: de map bevat de inhoud van die repository.
   - **Alle repository's**: de map bevat één submap per repository, met de sleutel als naam. Repository's zonder submap blijven ongemoeid.
4. Zet eventueel **Metadata meenemen** aan om ook eigenschappen en andere metadatabestanden uit de map te lezen.
5. Zet eventueel **Uitgebreid logboek** aan om elk bestand te noemen dat de server verwerkt.
6. Kies **Importeren** en bevestig.

De bestanden worden aan de repository toegevoegd. Een bestand op een pad dat al bestaat, wordt vervangen.

Alleen lokale en gefedereerde repository's van het huidige projectbereik worden aangeboden. Zijn die er niet, dan meldt het scherm *Er zijn geen lokale of gefedereerde repository's in dit bereik.*

## Een repository exporteren

Het tabblad **Exporteren** schrijft de bestanden van een lokale of gefedereerde repository naar een map op de server, met de opties **Metadata meenemen**, **.m2-compatibele export maken** (de indeling van een lokale Maven-repository, met checksumbestanden) en **Uitgebreid logboek**.

> **Let op:** De huidige server ondersteunt het exporteren van repository's niet, dus het tabblad **Exporteren** wordt niet getoond. Wil je bestanden eruit halen, download ze dan, of gebruik een client van het pakketformaat. Zie [Uploaden, downloaden en verwijderen](/docs/artifacts/upload-download-delete).

## De runs volgen

**Imports en exports op de server** toont recente runs met hun status: **In de wachtrij**, **Bezig**, **Klaar**, **Mislukt** of **Geannuleerd**. Lange runs lopen op de server door nadat je de pagina verlaat. Kies **Taken vernieuwen** om de lijst bij te werken. **Logboek van de server** toont het logboek dat de server voor een run teruggaf.

## Systeemimport en -export

Een volledige systeemexport of -import (configuratie, gebruikers, groepen, permissies en repository's in één keer) heeft een eigen scherm, **Systeemimport & -export**. De huidige server ondersteunt dat niet, dus dat scherm is niet beschikbaar. Zie [Beheer](/docs/administration/index).
