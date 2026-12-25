---
title: Grenzen van de native runtime
description: Welke functies de zelfstandige native registry biedt en wanneer je het volledige platform nodig hebt.
order: 12
---

# Grenzen van de native runtime

De tabellen op deze pagina gelden voor de zelfstandige native runtime. Op het [volledige platform](/docs/containers/full-registry) kun je onder andere Dockerfiles bouwen, signatures controleren en images tussen locaties repliceren.

De webapp toont de belangrijkste punten onder **Niet beschikbaar in deze runtime** op de pagina [Builds](/container-builds) en in **Instellingen** van een repository. Zo zie je een ontbrekende knop nooit aan voor een geslaagde controle of een dienst die stilletjes draait.

## Vermeld in de webapp

| Functie | Native runtime |
| --- | --- |
| **Dockerfile-builds** | Builds verpakken één gecontroleerd bestand als scratch-laag. Er draait geen Dockerfile of commando. Zie [Builds](/docs/containers/builds). |
| **Buildtriggers** | Geen VCS-provider, webhook of CI-trigger start een build. Start builds in de webapp of via de API. |
| **Kwetsbaarheidsscans** | Er draait geen scanner. Images tonen alleen inventarisgegevens die iemand voor een digest heeft gepubliceerd. Zie [Toeleveringsketen](/docs/supply-chain/index). |
| **Image-ondertekening** | Handtekeningen worden als gewone artefacten opgeslagen en nooit geverifieerd. |
| **Geo-replicatie** | Blobs staan op één opslaglocatie. Spiegelen kopieert alleen tussen repositories in dit register. |
| **Garbage collection** | Retentie verwijdert tags. Inhoud zonder tag wordt niet opgeruimd en telt mee voor de opslag. |
| **Externe meldingen** | Meldingen verschijnen alleen in je browser. Geen webhook, e-mail of chat. |

## Ook niet beschikbaar

| Functie | Wat er wel is |
| --- | --- |
| Een repository verwijderen | Archiveren; zie [Repositories](/docs/containers/repositories#archiveren-en-herstellen) |
| Een organisatie verwijderen of hernoemen | Niets |
| Een image, laag of manifest op digest verwijderen | Alleen tags verwijderen |
| Repositories aanmaken bij de eerste push | Maak de repository eerst in de webapp aan |
| Geneste imagenamen zoals `org/team/app` | Namen zijn altijd `<org>/<repo>` |
| Pull-through-cache voor externe registers zoals Docker Hub | Images zelf pushen, of spiegelen binnen een organisatie |
| Anoniem pullen | Elk verzoek vraagt een account; interne repositories staan open voor ingelogde accounts |
| Tokenauthenticatie voor clients | Basic authentication met een accountsleutel |
| Robotaccounts aanmaken in de webapp | Serviceaccounts die een operator aanmaakt; zie [Organisaties, teams en leden](/docs/containers/organizations#accounts-voor-automatisering-en-ci) |
| Regels voor standaardrechten | Organisatierollen gelden voor elke repository |
| Quota per repository | Eén quotum per organisatie |
| Onveranderbare tags op patroon, of een vervaldatum uit imagelabels | Losse tags beschermen of laten verlopen |
| Blobs koppelen vanuit een andere repository (cross-repository mount) | Clients uploaden de laag opnieuw; de opslag wordt toch gedeeld |
| Referrers filteren op artefacttype | De referrers-API geeft alle bijlagen terug |
| Een volledige audittrail in de webapp | De laatste 2.000 gebeurtenissen per organisatie |
| Containerrepositories op de legacy-compatibiliteitsbackend | Gebruik de IndentiaDB-runtime |

Grenzen die voor heel Arsenal gelden, staan in [Beperkingen](/docs/reference/limitations).
