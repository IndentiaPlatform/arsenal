---
title: Toeleveringsketen
description: Wat Arsenal over de softwaretoeleveringsketen vastlegt, wat het zelf berekent en wat het nooit beslist.
order: 0
---

# Toeleveringsketen

De functies voor de toeleveringsketen helpen je vragen te beantwoorden zoals "welke productieapplicaties draaien een image met deze bevinding?" of "welke builds moeten opnieuw, omdat hun basisimage een probleem heeft?". Ze werken met **gegevens die iemand heeft gepubliceerd**: inventarissen van images, componenten, licenties, bevindingen, workloads en builds.

> **Waarschuwing:** Arsenal scant geen images, verifieert geen handtekeningen en keurt geen images goed of af. Statussen zoals `approved` of `rejected` en elke bevinding komen van degene die de inventaris publiceerde. Arsenal slaat ze op, legt verbanden en rapporteert erover. Lees een rapport als antwoord over de gepubliceerde gegevens, niet als beveiligingsgoedkeuring.

## Wat Arsenal wel en niet doet

| Arsenal doet | Arsenal doet niet |
| --- | --- |
| Een inventaris alleen accepteren uit een vrijgegeven bestand, en de opbouw controleren voordat hij wordt opgeslagen | SBOM's of inventarissen genereren |
| Elke inventaris opslaan als onveranderbare revisie, met de SHA-256 als naam | Een scanner voor kwetsbaarheden, licenties of malware draaien |
| Vijf impactrapporten berekenen over één revisie | Handtekeningen of attestaties verifiëren |
| De laatst gepubliceerde inventaris tonen bij een containerimagedigest | Een pull of uitrol tegenhouden vanwege een bevinding of de status `rejected` |
| Alles per tenant gescheiden houden | Controleren of gepubliceerde bevindingen, leveranciers of licenties kloppen |

Wat Arsenal zelf berekent, is het **werk in de graaf**: afhankelijkheden, basisimages en workloads volgen binnen een gepubliceerde inventaris. De feiten aan de uiteinden van die graaf zijn van de publicerende partij.

## Waar je het vindt

Op de IndentiaDB-runtime zien systeembeheerders **Toeleveringsketen** op [/admin/supply-chain](/admin/supply-chain) en **Taken** op [/admin/jobs](/admin/jobs), in de groep **Operaties** van de zijbalk. Andere accounts zien deze schermen niet.

| Taak | Pagina |
| --- | --- |
| Een inventaris voorbereiden en publiceren | [Een inventaris publiceren](/docs/supply-chain/inventory) |
| De impactrapporten draaien | [Rapporten over de toeleveringsketen](/docs/supply-chain/reports) |
| De inventaris van één containerimage bekijken | [Inventaris bij containerimages](/docs/supply-chain/image-evidence) |

## Op de legacy-compatibiliteitsbackend

De legacy-compatibiliteitsbackend heeft eigen schermen voor beveiligingsscans, beleid, bewaking, SBOM's, curatie, bewijs, governance, buildinfo, releasebundels, levenscyclusfasen en distributie. Die zijn afhankelijk van diensten van die backend en bestaan niet op de IndentiaDB-runtime. Zie:

- [Scans, bewijs en governance op de legacy-backend](/docs/supply-chain/legacy-security)
- [Builds, releasebundels en distributie op de legacy-backend](/docs/supply-chain/legacy-releases)

## Zie ook

- Quarantaine en vrijgave van generieke bestanden staan in [Artefacten](/docs/artifacts/index).
- Beoordelen en vrijgeven van modelsnapshots staat in [Modellen](/docs/models/index).
- Het draaien van de wachtrijworker die taken verwerkt, is een taak voor de operator; zie [Operatie](/docs/operations/index).
