---
title: Aan de slag
description: Wat Arsenal is, welke backend je gebruikt en de eerste stappen van inloggen tot je eerste download.
order: 0
---

# Aan de slag

Arsenal is een registry voor artefacten, container-images en machine-learningmodellen. Buildtools en package managers halen er pakketten uit en publiceren ernaar; mensen gebruiken de webapp om te bladeren, te zoeken, te uploaden en te beoordelen wat er staat.

## Twee backends, één webapp

Dezelfde webapp draait op een van twee backends. Wat je ziet, hangt af van de backend van jouw installatie.

| Backend | Wat de webapp biedt |
|---|---|
| Native backend op IndentiaDB | Bestanden zoeken, uploaden en downloaden per repository, je eigen toegangsrechten, de modelhub en modelcatalogus, en containerrepositories. Beheerders krijgen daarnaast rapporten over de toeleveringsketen, taken en het overzicht van identiteitsproviders. |
| Compatibiliteitsbackend (legacy) | De volledige platformwerkruimte: repositorybrowser, pakketten, builds, release bundles, zoeken en AQL, projecten en het onderdeel Beheer. Welke acties verschijnen, hangt af van de services die de server aanbiedt. |

Je herkent ze aan de linkerbalk. De compatibiliteitsbackend toont **Platform** en (voor beheerders) **Beheer**; de native backend toont één balk met **Artefacten**, **Modelhub** of **Modelcatalogus**, en de containerpagina's.

> **Let op:** Een functie die de server niet aanbiedt, is verborgen of toont **Niet beschikbaar op deze server**. Dat is zo bedoeld en geen fout.

## Eerste stappen

1. [Log in](/docs/getting-started/sign-in) met je organisatieaccount of een Arsenal-account.
2. Leer [de indeling van de werkplek](/docs/getting-started/workbench) kennen: kopbalk, linkerbalk, zijbalk, projectbereik en taal.
3. [Vind wat je zoekt](/docs/getting-started/finding-things) met het zoekveld in de kopbalk of het zoekpalet.
4. Doe [je eerste upload en download](/docs/getting-started/first-upload).
5. [Stel je client in](/docs/getting-started/set-me-up) (Maven, npm, pip, Docker en andere) met **Instellen**.

## Verder lezen

- [Concepten](/docs/concepts/index) legt repositories, pakketten, projecten en rechten uit.
- [Artefacten](/docs/artifacts/index) behandelt de repositorybrowser, pakketformaten en zoeken.
- [Modellen](/docs/models/index) behandelt de modelhub.
- [Containers](/docs/containers/index) behandelt container-images.
- [Woordenlijst](/docs/reference/glossary) zet de gebruikte termen op een rij.
