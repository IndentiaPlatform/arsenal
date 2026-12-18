---
title: Een model importeren
description: Een model op een vaste revisie uit een toegestane bron synchroniseren naar een Arsenal-repository.
order: 1
---

# Een model importeren

Beheerders importeren modellen op **Modelhub** (`/admin/models`). Arsenal kopieert elk bestand van het model op één exacte commit en houdt de versie privé tot iemand hem vrijgeeft.

Deze pagina geldt alleen voor de native backend.

## Voordat je begint

De beheerder van de server bepaalt uit welke bronnen je mag importeren. Is er geen ingesteld, dan staat op de kaart **Configureer ARSENAL_MODEL_SOURCES om te kunnen importeren.** en kun je geen synchronisatie starten. Vraag het de serverbeheerder, of zie [Operatie](/docs/operations/index).

Toegangsgegevens voor een bron blijven op de server. De kaart toont per bron of die een **Token op de server** of **Anonieme toegang** gebruikt.

Gebruik een aparte repository voor modellen, met uitdrukkelijk toegekende rechten. Iedereen met `read` erop kan vrijgegeven modellen downloaden; iedereen met `write` kan ook bewijs koppelen en nieuwe modelbestanden uploaden.

## Een synchronisatie starten

1. Open **Modelhub**. Bovenaan staat de kaart **Model synchroniseren**.
2. Kies de **Bron**.
3. Vul het **Model** in als `team/model`.
4. Vul de **Revisie** in: een branch, een tag of een volledige commit-hash van 40 tekens in kleine letters. Standaard staat er `main`.
5. Vul de sleutel in bij **Arsenal-repository**. Standaard staat er `models`.
6. Kies **Synchronisatie starten**.

Arsenal zet de revisie bij de start om naar één commit. Latere wijzigingen aan de branch bij de bron hebben geen invloed op deze import.

## De voortgang volgen

De statusregel toont de status, het model, het aantal verwerkte bestanden en de gekopieerde bytes. De statussen zijn **bezig**, **opslaan**, **voltooid**, **mislukt** en **geannuleerd**.

- **Synchronisatie annuleren** stopt een lopende import bij het volgende controlepunt.
- Is de import **voltooid**, kies dan **Versie beoordelen** om hem te openen. Zie [Beoordelen en vrijgeven](/docs/models/reviewing-and-releasing).
- Mislukt de import, dan staat de fout naast de status. Niets uit een mislukte import kun je beoordelen of downloaden.

De import loopt op de server door als je de pagina verlaat. Een onderbroken overdracht, bijvoorbeeld na een herstart, vraagt om een nieuwe synchronisatie.

## Wat Arsenal tijdens de import controleert

- Elk bestand wordt vergeleken met de hash die de bron ervoor opgeeft. Wijkt die af, dan mislukt de import.
- Ontbrekende of niet-ondersteunde bestanden laten de hele import mislukken. Arsenal importeert alleen databestanden, nooit code of pickle-bestanden. Zie [Metadata, controles en evaluaties](/docs/models/metadata-and-evaluations).
- Importeer je hetzelfde model en dezelfde commit opnieuw, dan controleert Arsenal de opgeslagen bestanden en blijft de vrijgavestatus staan. Een andere bestandslijst voor een bestaande commit wordt geweigerd.

## Grenzen

| Grens | Waarde |
|---|---|
| Bestanden per versie | 4096 |
| Grootte per versie | 512 GiB |
| Duur per import | 6 uur |
| Gelijktijdige bestandsoverdrachten | 3 per serverproces |

> **Let op:** Geplande imports en replicatie van modellen in twee richtingen via Git lopen via een beheertool op de server, niet via de webapp. Zie [Operatie](/docs/operations/index).
