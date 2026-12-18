---
title: Upgrades en migratie
description: De IndentiaDB-runtime bijwerken, en een register van de legacy-backend naar IndentiaDB overzetten.
order: 7
---

# Upgrades en migratie

## De IndentiaDB-runtime bijwerken

De native runtime kent geen schemamigraties voor de database; hij leest en schrijft records met versies in IndentiaDB. Een upgrade is het vervangen van het binary, de workerscripts en de webbundel.

1. Bouw en verpak de nieuwe versie (zie [Installatie](/docs/operations/installation)) en controleer de checksums.
2. Test eerst tegen een wegwerptenant.
3. Stop de API (SIGINT) en de workers.
4. Vervang `bin/arsenal-indentiadb`, de scripts in `registry/` en de bestanden van de webclient. Werk ze samen bij: webclient, API en worker verschijnen als één versie.
5. Start de API en de workers met dezelfde omgeving.
6. Controleer `/readyz`, log in en vergelijk de versie onderaan de pagina (**Arsenal v...**) met de release die je hebt geïnstalleerd.

Bewaar het vorige pakket, zodat je terug kunt. Maak vóór elke upgrade een back-up (zie [Opslag en back-up](/docs/operations/storage-and-backup)).

> **Let op:** Lopende OIDC-aanmeldingen gaan verloren als de API herstart. Browsersessies blijven bestaan, omdat ze in IndentiaDB staan.

## Overstappen vanaf de legacy-backend

Je kunt een register van de legacy-backend (PostgreSQL) naar IndentiaDB overzetten. Dat is een offline migratie, alleen voor beheerders, met een schrijfstop. De bron blijft alleen-lezen, zodat je er weer naar terug kunt.

### Wat er meegaat

| Data | Gereedschap |
| --- | --- |
| Generieke bestanden op het bestandssysteem, met grootte en SHA-256 | `registry/export.sql`, optioneel `registry/verify-downloads.mjs`, daarna `node registry/cli.mjs migrate` |
| Accounts en onvoorwaardelijke repositoryrechten | `registry/export-accounts.sql`, daarna `stage-accounts` |
| Openstaande scantaken | `registry/export-jobs.sql`, daarna `stage-scans` |
| Taakhistorie, als alleen-lezenverwijzingen | `registry/export-job-history.sql`, daarna `stage-history` |

### Wat er niet meegaat

Inhoud in S3, metadata van pakketformaten, beleidshistorie, replicatiestatus, andere wachtrijen, globale rollen, voorwaardelijke rechten, instellingen van identiteitsproviders, wachtwoorden, sessies en MFA-registraties. Houd de bron beschikbaar voor elke werkwijze die je nog niet hebt overgezet.

### De stappen in het kort

1. Zet een schrijfstop op de bron en stop de planners. Wacht tot lopende scans klaar zijn.
2. Exporteer catalogus, accounts, scanwachtrij en historie binnen dezelfde schrijfstop, met `psql` tegen de bron. Houd elke export privé (`umask 077`).
3. Draai desgewenst `verify-downloads.mjs` met `ARSENAL_SOURCE_URL` en `ARSENAL_SOURCE_TOKEN`, zodat bestanden die eerder te downloaden waren zichtbaar blijven.
4. Draai `migrate` tegen een consistente snapshot van de bronopslag. Het controleert elk bestand en geeft de catalogusrevisie terug.
5. Zet `ARSENAL_CATALOG` op die revisie en importeer daarna accounts, scans en historie.
6. Controleer elk account met `account show` en activeer het met `account rotate`. Geïmporteerde accounts starten uitgeschakeld en zonder beheerdersrechten.
7. Wijs de clients naar de nieuwe instantie.

```sh
umask 077
bws run -- psql -X -qAt -v ON_ERROR_STOP=1 -f registry/export.sql > source.jsonl
catalog=$(bws run -- node registry/cli.mjs migrate source.jsonl /mnt/arsenal/storage | jq -er .revision)
bws run -- node registry/cli.mjs find "$catalog" libs demo
```

De volledige procedure, inclusief geërfde groepsrechten en de afhandeling van scans, staat in `docs/indentiadb.md` in de repository.

### Terug naar de bron

Mislukt de controle, houd dan de schrijfstop aan en stuur de clients terug naar de bron. Verwerk eventuele schrijfacties op de nieuwe instantie voordat je overschakelt.

## Upgrades van de legacy-backend

De legacy-backend voert bij het starten genummerde PostgreSQL-migraties uit en ondersteunt terugdraaien met `SKIP_MIGRATIONS=true`. Zie `docs/operations/rollback.md` in de repository. Dat geldt niet voor de IndentiaDB-runtime.
