---
title: Beoordelen en vrijgeven
description: Een geïmporteerde modelversie controleren en vrijgeven aan lezers, of de vrijgave intrekken.
order: 2
---

# Beoordelen en vrijgeven

Een geïmporteerd model is een versie: één model op één commit, met een manifest dat elk bestand noemt, met grootte en SHA-256. Lezers zien een versie pas als een beheerder hem vrijgeeft.

Deze pagina geldt alleen voor de native backend.

## De versie vinden

Op **Modelhub** toont de kaart **Versies** de versies in de repository die bij **Arsenal-repository** staat. Elke regel toont het model, de eerste 12 tekens van de commit, het aantal bestanden, de grootte, het moment van importeren en een status:

| Status | Betekenis |
|---|---|
| **te beoordelen** | Geïmporteerd, niet vrijgegeven. Alleen beheerders zien hem. |
| **vrijgegeven** | Lezers van de repository kunnen hem zien en downloaden. |
| **ingetrokken** | De vrijgave is ingetrokken. Nieuwe downloads stoppen. |

Kies een regel om het beoordelingspaneel te openen.

## Wat je controleert

Het beoordelingspaneel toont:

- het model, de bron en de commit;
- metadata uit de bestanden, zoals architectuur, datatype, kwantisatie, licentie, **Bestanden met gewichten** en **tensorelementen**;
- **Geïmporteerd door** en de **Manifest SHA-256**;
- **Controles** met het controleprofiel en het aantal **evaluatierapporten**, gevolgd door de hash van elk gekoppeld rapport;
- **Bestanden en controlesommen**, met elk pad, de grootte en de SHA-256;
- **Manifest JSON**, om het volledige manifest te downloaden;
- de geschiedenis van vrijgaven en intrekkingen, met wie ze deed en wanneer.

Controleer zelf de herkomst, de licentie en of het model geschikt is voor het doel. De controles van Arsenal kijken alleen naar het bestandsformaat; ze bewijzen niet dat een model veilig of geschikt is. Zie [Metadata, controles en evaluaties](/docs/models/metadata-and-evaluations).

## Een versie vrijgeven

1. Open de versie.
2. Kies **Versie vrijgeven**.
3. Lees de vraag *Deze versie vrijgeven voor lezers van de repository en main naar deze versie laten verwijzen?* en kies **Vrijgave bevestigen**, of **Annuleren**.

Wat een vrijgave doet:

- De eerste vrijgave van een model maakt het zichtbaar voor lezers.
- Een latere vrijgave van een andere commit laat `main` naar die commit wijzen.
- Andere vrijgegeven commits blijven beschikbaar via hun eigen commit-hash.

## Een vrijgave intrekken

1. Open een vrijgegeven versie.
2. Kies **Vrijgave intrekken**.
3. Lees *Nieuwe downloads van deze versie stoppen?* en kies **Intrekking bevestigen**.

Wees `main` naar de ingetrokken versie, dan is `main` niet beschikbaar tot je opnieuw een versie vrijgeeft. Bij een ingetrokken versie staat weer **Versie vrijgeven**, dus je kunt een intrekking terugdraaien.

> **Let op:** Intrekken stopt alleen nieuwe downloads. Kopieën die clients al hebben gedownload of in hun cache hebben, haal je niet terug.

## Als twee beheerders tegelijk beslissen

Elk besluit wordt gecontroleerd tegen het aantal besluiten dat al is genomen. Heeft iemand anders de versie vrijgegeven of ingetrokken nadat jij hem opende, dan wordt jouw besluit geweigerd. Open de versie opnieuw, bekijk de huidige status en beslis opnieuw.
