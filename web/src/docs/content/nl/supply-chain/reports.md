---
title: Rapporten over de toeleveringsketen
description: De vijf impactrapporten draaien over een gepubliceerde inventaris en precies begrijpen wat elk rapport selecteert.
order: 2
---

# Rapporten over de toeleveringsketen

De pagina **Toeleveringsketen** draait vijf rapporten over één gepubliceerde inventarisrevisie. Elk rapport volgt de verbanden in de inventaris (afhankelijkheden, basisimages, workloads en builds) en somt op wat het vindt. De bevindingen, statussen, licenties en leveranciers in de resultaten zijn gegevens van de publicerende partij.

## Een rapport draaien

Je moet systeembeheerder zijn.

1. Open [Toeleveringsketen](/admin/supply-chain).
2. Kies de **Inventarisrevisie**. Kies een van de revisieknoppen, of typ of plak de SHA-256. Is er maar één revisie, dan is die al gekozen.
3. Kies het **Rapport**.
4. Vul bij rapporten die dat ondersteunen eventueel een **Bevinding (optioneel)** in, bijvoorbeeld `CVE-2021-44228`, om het rapport tot één bevinding te beperken. De waarde moet exact overeenkomen.
5. Kies **Rapport tonen**.

Het resultaat toont de naam van het rapport, het aantal resultaten, het tijdstip van vastleggen, de revisie en een tabel. Waarden met meer gegevens, zoals het bewijs per leverancier, open je met **Details**.

Kies in plaats daarvan **In wachtrij** om het rapport als taak te draaien. Arsenal opent dan [Taken](/admin/jobs) met die taak, waar je hem kunt volgen en het resultaat later kunt lezen.

De revisieknoppen tonen 25 revisies tegelijk, gesorteerd op hash en niet op datum. Blader met **Vorige** en **Volgende**. Het tijdstip van vastleggen zie je zodra je een rapport draait.

## De rapporten

| Rapport | Filter op bevinding | Kolommen |
| --- | --- | --- |
| Getroffen applicaties | Ja | `application`, `workload`, `image`, `digest`, `package`, `issue` |
| Licenties | Nee | `image`, `digest`, `package`, `license` |
| Afgekeurde images | Nee | `workload`, `image`, `digest` |
| Opnieuw bouwen | Ja | `build`, `digest`, `base`, `issue` |
| Leveranciers | Ja | `supplier`, `risks`, `evidence` |

### Getroffen applicaties

Toont draaiende workloads in de omgeving `production` waarvan het image een component met een bevinding bevat, direct of via andere componenten.

- Alleen workloads die als draaiend zijn gemarkeerd, tellen mee.
- Alleen de omgeving met precies de naam `production` telt mee.
- Bevindingen die op het image zelf staan in plaats van op een component, vallen erbuiten.

Hiermee beantwoord je: "Welke productieapplicaties draaien iets dat door deze bevinding wordt geraakt?"

### Licenties

Toont indirecte componenten (afhankelijkheden van afhankelijkheden) waarvan de licentie in `forbiddenLicenses` van de inventaris staat.

- Componenten waar het image direct van afhangt, vallen erbuiten; dit rapport gaat over licenties die via andere pakketten zijn binnengekomen.
- De licentie moet exact overeenkomen met een verboden ID.

### Afgekeurde images

Toont draaiende workloads, in elke omgeving, die een image gebruiken dat de publicerende partij als `rejected` heeft gemarkeerd.

Arsenal keurt zelf geen images af. De status komt uit de inventaris, en een afgekeurd image kan nog steeds worden gepulld en uitgerold.

### Opnieuw bouwen

Toont builds waarvan het image, direct of via andere basisimages, is gebaseerd op een image met een bevinding, op het basisimage zelf of op een van de componenten daarvan. `base` is de digest van het getroffen basisimage.

Hiermee beantwoord je: "Welke builds moeten opnieuw, omdat een basisimage deze bevinding heeft?"

### Leveranciers

Groepeert indirecte componenten met bevindingen per leverancier, en zet leveranciers op volgorde van het aantal bevindingen (`risks`). **Details** in `evidence` toont per geval de imagedigest, het pakket en de bevinding.

Net als bij het licentierapport vallen directe afhankelijkheden erbuiten.

## Resultaten lezen

- Een leeg resultaat betekent dat de gepubliceerde gegevens niets opleveren. Het betekent niet dat een image veilig is.
- Resultaten gaan alleen over de images en workloads in die revisie. Publiceer een nieuwe inventaris om wijzigingen te zien.
- Elk rapport draait op één revisie tegelijk. Wil je vergelijken, draai dan hetzelfde rapport op twee revisies.
