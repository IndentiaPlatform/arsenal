---
title: Containers
description: Hoe het containerregister van Arsenal in elkaar zit en waar je elk onderdeel vindt.
order: 0
---

# Containers

Arsenal heeft een ingebouwd OCI-containerregister. Images push en pull je met gangbare OCI-clients zoals podman, docker en skopeo. Organisaties, repositories, tags en toegang beheer je in de webapp.

Deze sectie beschrijft de zelfstandige native runtime. Gebruik je het volledige platform met lokale, remote en virtuele repositories? Ga naar [Docker en OCI op het volledige platform](/docs/containers/full-registry). Beide runtimes kunnen IndentiaDB gebruiken.

## Opbouw

Het register heeft twee niveaus:

- Een **organisatie** is een namespace, bijvoorbeeld `studio`. Daarin staan repositories, teams, rollen van leden en een opslagquotum.
- Een **repository** hoort bij één organisatie, bijvoorbeeld `studio/api`. Daarin staan images (manifesten, opgeslagen op digest), tags die naar die images wijzen, de taghistorie, builds en instellingen.

Een imageverwijzing heeft dus altijd de vorm `<registry-host>/<org>/<repo>:<tag>` of `<registry-host>/<org>/<repo>@sha256:<digest>`. Diepere namen zoals `<org>/<team>/<repo>` worden niet ondersteund.

Containermetadata staat per tenant en los van generieke bestanden. De webapp en de register-API gebruiken dezelfde gegevens over organisaties en repositories. Wat je met een client wijzigt, zie je dus meteen in de webapp, en andersom.

## Waar je het vindt

In de zijbalk staan onder **Containers** vier items:

| Item | Route | Wat je er doet |
| --- | --- | --- |
| Organisaties | [/organizations](/organizations) | Organisaties aanmaken, teams, leden en quota beheren |
| Containerrepositories | [/containers](/containers) | Repositories zoeken in alle organisaties die je kunt zien |
| Builds | [/container-builds](/container-builds) | Buildhistorie van alle repositories die je kunt zien |
| Gebruikslog | [/usage-logs](/usage-logs) | Gebeurtenissen van het register filteren en exporteren |

Een repositorypagina staat op `/containers/<org>/<repo>` en heeft de tabbladen **Activiteit**, **Tags**, **Images**, **Taghistorie**, **Builds**, **Gebruikslog** en **Meldingen**. Eigenaren van de organisatie zien ook **Spiegeling**. Beheerders van de repository zien ook **Toegang** en **Instellingen**.

De gegevens worden elke 30 seconden opnieuw geladen. Met **Vernieuwen** boven aan de pagina laad je ze direct.

## Wie wat mag

| Rol | Waar die vandaan komt | Wat je ermee mag |
| --- | --- | --- |
| Systeembeheerder | Accountvlag, gezet door een operator | Alles, in elke organisatie. Alleen systeembeheerders maken organisaties aan en starten builds. |
| Eigenaar van de organisatie | Rol Beheer op de organisatie | Teams, leden, quotum, spiegeling en alle repositories van de organisatie beheren |
| Beheer | Recht op repository of organisatie | Repository-instellingen, toegang, archiveren en herstellen, tags beschermen |
| Schrijven | Recht op repository of organisatie | Pushen, tags maken, verplaatsen, laten verlopen, verwijderen en terugzetten, images naar binnen kopiëren |
| Lezen | Recht, of een interne repository | Pullen, tags, images, historie en logs bekijken |

De hoogste rol uit je accountrecht, je teams en je organisatierol telt. De details staan in [Organisaties, teams en leden](/docs/containers/organizations).

## In deze sectie

- [Organisaties, teams en leden](/docs/containers/organizations)
- [Repositories](/docs/containers/repositories)
- [Client instellen: inloggen, pushen en pullen](/docs/containers/client-setup)
- [Tags](/docs/containers/tags)
- [Images en kopiëren](/docs/containers/images)
- [Taghistorie en terugzetten](/docs/containers/tag-history)
- [Builds](/docs/containers/builds)
- [Spiegelen](/docs/containers/mirroring)
- [Activiteit, gebruikslog en meldingen](/docs/containers/activity-and-logs)
- [Opslag en quota](/docs/containers/storage-and-quotas)
- [Registerfouten](/docs/containers/errors)
- [Niet beschikbaar](/docs/containers/not-available)

Gepubliceerde inventarissen en rapporten over de toeleveringsketen van images vind je onder [Toeleveringsketen](/docs/supply-chain/index).
