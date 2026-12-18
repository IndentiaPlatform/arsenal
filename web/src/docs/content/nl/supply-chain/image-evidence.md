---
title: Inventaris bij containerimages
description: De gepubliceerde inventaris van één imagedigest bekijken op de imagepagina, en wat dat blok wel en niet vertelt.
order: 3
---

# Inventaris bij containerimages

Noemt een inventaris de digest van een containerimage, dan zien systeembeheerders die gegevens op de imagepagina van het containerregister, in het blok **Gepubliceerde inventaris**.

## Het blok openen

1. Open een repository in [Containerrepositories](/containers) en kies het tabblad **Images**.
2. Open een image via de digest.
3. Scrol naar **Gepubliceerde inventaris**.

Het blok is alleen zichtbaar voor systeembeheerders, en de server antwoordt ook alleen hen.

## Wat het blok toont

Arsenal zoekt de digest op in elke gepubliceerde revisie en toont de revisie met het meest recente tijdstip van vastleggen.

- Een badge met de `status` van het image uit de inventaris: `approved`, `rejected` of `unknown`. `rejected` staat in rood.
- Het tijdstip van vastleggen en een link **Rapporten** naar [Toeleveringsketen](/admin/supply-chain).
- De revisiehash.
- **Bevindingen**: bevindingen die op het image zelf staan, als die er zijn.
- Een tabel met componenten, met **Package**, **Leverancier**, **Licentie** en **Bevinding**. Daarin staat elke component waar het image direct of indirect van afhangt. Een component met meerdere licenties of bevindingen staat er één keer per combinatie in.
- Een tabel met **Workload**, **Omgeving** en **Status** van workloads die dit image gebruiken, als de inventaris die noemt.

Elke tabel bevat hooguit 501 regels. Is die grens bereikt, dan staat er "Resultaat begrensd tot 501 regels per tabel."

Noemt geen enkele revisie de digest, dan staat er "Geen gepubliceerde inventaris voor deze digest."

## Hoe je het leest

> **Waarschuwing:** Het blok herhaalt wat is gepubliceerd. Een badge `approved` is de beslissing van iemand anders, vastgelegd in de inventaris. Arsenal heeft het image niet gescand, geen handtekening geverifieerd en niets goedgekeurd, en een `rejected` image is nog steeds te pullen.

- Er wordt alleen op digest gezocht, nooit op tag of repositorynaam. Dezelfde digest in twee repositories toont dezelfde inventaris.
- Een tag verplaatsen verplaatst de inventaris niet mee. Open de digest waar de tag nu naar wijst.
- Een image zonder gepubliceerde inventaris is niet "schoon"; er zijn simpelweg geen gegevens.
- Ernaast toont **Bijlagen en attestaties** manifesten die aan het image hangen, zoals handtekeningen of SBOM's die met een client zijn gepusht. Arsenal leest of verifieert die niet; het toont ze alleen. Zie [Images en kopiëren](/docs/containers/images).

Hoe je de gegevens achter dit blok publiceert of bijwerkt, lees je in [Een inventaris publiceren](/docs/supply-chain/inventory).
