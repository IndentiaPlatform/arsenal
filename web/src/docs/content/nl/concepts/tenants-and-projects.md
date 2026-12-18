---
title: Tenants en projecten
description: Hoe een installatie is ingedeeld in een tenant en projecten, en hoe het projectbereik beperkt wat je ziet.
order: 2
---

# Tenants en projecten

## Tenants

Een tenant is de buitenste grens in IndentiaDB. Op de native backend bedient elke Arsenal-installatie precies één tenant, die de operator instelt bij het starten van de server. Alle accounts, bestanden, besluiten en modelversies van de installatie staan in de grafen van die tenant, en de operator beperkt de databasetoegang van de installatie tot die tenant.

In de webapp kies je nooit een tenant. Heeft je organisatie gescheiden registry's nodig, dan draait ze aparte installaties.

De compatibiliteitsbackend kent geen tenants. Die gebruikt projecten.

## Projecten

Op de compatibiliteitsbackend bundelt een project:

- **repository's** die eraan zijn toegewezen, plus repository's die vanuit elders met het project zijn gedeeld;
- **leden**: gebruikers en groepen met projectrollen;
- **rollen** die alleen binnen het project gelden;
- eigen **omgevingen** en **fasen**, naast de globale;
- een optioneel **opslagquotum**, getoond als **Binnen quotum**, **Bijna aan quotum** of **Boven quotum**.

Elk project heeft een **Sleutel**, zoals `payments`. Repository's die bij geen enkel project horen, staan bij de niet-toegewezen repository's. Beheerders beheren projecten onder [Projecten](/admin/projects); zie [Beheer](/docs/administration/index).

## Het projectbereik

Het veld **Projectbereik** in de kopbalk beperkt wat je ziet tot één project:

- [Artefacten](/artifacts) toont alleen de repository's van het project.
- [Pakketten](/packages), builds, release bundles en zoekopdrachten beslaan alleen die repository's.
- Een aantal beheerlijsten, zoals opruimbeleid en omgevingen, tonen de items van het project.

Kies **Alle projecten** om het bereik weg te halen. Het bereik is onderdeel van het adres (`?project=<key>`), dus een link die je deelt, houdt het vast.

> **Let op:** Het bereik filtert alleen. Het geeft geen toegang: je ziet nog steeds alleen wat je rechten toestaan.

De native backend heeft geen projecten en geen bereikkeuze.
