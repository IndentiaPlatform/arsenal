---
title: Beperkingen
description: Wat de IndentiaDB-runtime nu niet doet, zodat je daar rekening mee kunt houden.
order: 3
---

# Beperkingen

Deze pagina noemt wat Arsenal op de IndentiaDB-runtime niet biedt. Een deel daarvan bestaat wel op de legacy-backend; dat staat erbij waar het geldt. Een scherm dat een ontbrekende functie nodig heeft, toont **Niet beschikbaar op deze server** in plaats van te doen alsof het werkt.

## Pakketten en bestanden

- **Alleen generieke bestanden.** De IndentiaDB-runtime slaat bestanden op per pad. Er zijn geen pakketindexen, versieoverzichten of afhankelijkheidsgrafen voor formaten zoals Maven, npm of PyPI.
- **Geen archiefbrowser, eigenschappeneditor, kopiëren, verplaatsen of herstellen uit de prullenbak.**
- **Bestanden tot 1 GiB** per upload.
- **Geen overschrijven.** Een tweede upload naar een bestaand pad wordt geweigerd. Verwijder het bestand eerst.
- **Bestanden handmatig vrijgeven of afwijzen gaat via de CLI** (`node registry/cli.mjs decision`). Daar is geen knop voor.
- **Geen geavanceerde zoekopdrachten.** Zoeken werkt op bestandsnamen, paden en SHA-256. Er zijn geen AQL-, GAVC-, archief-, datum- of eigenschapsqueries.
- **Geen editors voor repositoryconfiguratie.** Lokale, proxy-, virtuele en gefedereerde repositories, replicatie en het koppelen van sites vragen de legacy-backend.

## Containers

- **Geen Dockerfile-builds.** Een build verpakt één gecontroleerd bestand als enkele laag. Er draait geen Dockerfile, shell of gebruikersopdracht.
- **Geen buildtriggers.** Geen VCS-, webhook- of CI-gebeurtenis start een build.
- **Geen kwetsbaarheidsscanner voor images.** Tags tonen alleen inventarisbewijs dat voor een digest is gepubliceerd.
- **Handtekeningen worden opgeslagen, niet gecontroleerd.** Ze worden bewaard als gewone artefacten.
- **Geen geo-replicatie.** Blobs staan op één opslaglocatie. Mirroring kopieert tussen repositories van hetzelfde register.
- **Geen garbage collection.** Bewaarbeleid verwijdert tags. Lagen waar niets meer naar verwijst, blijven staan en tellen mee voor het quotum.
- **Meldingen verschijnen alleen in de browser.** Er gaat niets per mail of webhook uit.
- **Manifesten verwijder je alleen per tag**, niet per digest.

## Modellen

- **Alleen importeren en uploaden.** Er is geen console voor datasets, MCP-servers, training, experimenten, serving of inferentie.
- **Modelbronnen en tokens zijn serverconfiguratie.** Je kunt in de app geen bron toevoegen.
- **Geen planningsscherm.** Geplande imports stel je op de server in.

## Accounts en inloggen

- **Geen editor voor gebruikers, rollen, groepen of tokens in de app.** Accounts beheer je met de beheer-CLI. Zie [Accounts en rechten](/docs/administration/accounts-and-access).
- **Geen promoveren of degraderen.** De CLI kan een bestaand account niet tot beheerder maken of dat terugdraaien.
- **Accountsleutels verlopen niet.** Vervang ze zelf.
- **Eén OIDC-issuer.** Meerdere providers, groepsprovisioning en providers bewerken in de app vragen de legacy-backend.
- **MFA stel je in bij de issuer.** Arsenal registreert geen tweede factoren.
- **Lopende aanmeldingen staan in het geheugen.** Een herstart verliest aanmeldingen die bezig zijn, en meer dan 2048 tegelijk worden geweigerd.
- **Geen projecten.** Projectdashboards, lidmaatschap en omgevingen vragen de legacy-backend.

## Bedrijfsvoering

- **Alleen loopback.** De API luistert op `127.0.0.1`. Voor TLS en toegang van buitenaf heb je een reverse proxy nodig. Zie [TLS en reverse proxy](/docs/operations/tls-and-reverse-proxy).
- **Geen ingebouwde rate limiting.** Stel verzoeklimieten in op de proxy.
- **Geen requestlogs, metrics of tracing.** Gebruik de proxylogs en de health checks.
- **Geen algemeen auditspoor of auditexport.** De gebruikslogs van containers en de taakhistorie zijn de enige activiteitsgegevens.
- **Geen console voor levenscyclus, back-up of herstel.** Maak zelf back-ups van IndentiaDB en de blobmap. Zie [Opslag en back-up](/docs/operations/storage-and-backup).
- **Geen webhooks, plug-ins of scherm voor systeeminstellingen.**
- **Geen Kubernetes- of Compose-manifesten** voor de IndentiaDB-runtime. De compose-bestanden in de repository zijn voor de legacy-backend.
- **De losse API stopt alleen op SIGINT.** Stel je servicemanager zo in dat hij SIGINT stuurt.
- **Geen apparaatconsole.** Apparaten inschrijven en updates op afstand vragen een aparte apparaatdienst.

## Bouwen vanaf de broncode

De publieke broncode heeft het private pakket `@indentia/ui` nodig om de webclient te installeren en te bouwen.

## Legacy-backend

Veel schermen in de webclient zijn voor de legacy-backend geschreven en werken daar nog: repositoryconfiguratie, scannen, beleid, webhooks, back-ups, systeeminstellingen en het beheer van gebruikers en groepen. Op de IndentiaDB-runtime tonen ze **Niet beschikbaar op deze server**. Om gegevens van de legacy-backend over te zetten, zie [Upgrades en migratie](/docs/operations/upgrades).
