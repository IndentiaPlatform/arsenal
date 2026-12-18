---
title: Veelgestelde vragen
description: Korte antwoorden op veelgestelde vragen over het gebruik en beheer van Arsenal.
order: 5
---

# Veelgestelde vragen

## Arsenal gebruiken

### Waarom staat er "Niet beschikbaar op deze server"?

De pagina hoort bij een functie die de IndentiaDB-runtime niet biedt. Kies **Terug naar artefacten** om terug te gaan. De volledige lijst staat bij [Beperkingen](/docs/reference/limitations).

### Ik heb een bestand geüpload. Waarom kan ik het niet downloaden?

Een nieuw bestand start als niet gescand. Het is pas te downloaden als het is vrijgegeven. Vraag het een beheerder; vrijgeven gaat met de beheer-CLI. Zie [Onderhoud en opruimen](/docs/administration/maintenance-and-cleanup).

### Kan ik een bestand op hetzelfde pad vervangen door een nieuwe versie?

Nee. Arsenal weigert een tweede upload naar een bestaand pad, zodat een pad altijd dezelfde inhoud betekent. Upload de nieuwe versie naar een nieuw pad, of verwijder eerst het oude bestand als je het recht `delete` hebt.

### Welke repositories kan ik gebruiken?

Open **Mijn toegang** op `/profile`. Daar zie je je rol en je rechten per repository. Zie [Mijn toegang](/docs/administration/my-access).

### Hoe log ik in met Docker of Podman?

Gebruik je accountnaam als gebruiker en je accountsleutel als wachtwoord:

```sh
bws run -- sh -c 'printf %s "$ARSENAL_KEY" | docker login registry.example.org -u ci-bot --password-stdin'
```

Imagenamen zien eruit als `registry.example.org/{organisatie}/{repository}:{tag}`. Zie [Containers](/docs/containers/index).

### Waarom ben ik uitgelogd?

Een browsersessie duurt 15 minuten en wordt verlengd zolang je werkt, tot hoogstens 8 uur na het inloggen. Daarna log je opnieuw in. Een wijziging aan je account, zoals een nieuwe sleutel of andere rechten, beëindigt je sessies ook.

### Single sign-on eindigt met "SSO-aanmelding mislukt". Waarom?

Meestal is je identiteit bij de issuer niet gekoppeld aan een Arsenal-account, of is dat account uitgeschakeld. Een beheerder voegt de koppeling op de server toe. Kies intussen **Terug naar inloggen** om met een accountsleutel in te loggen. Zie [OIDC inrichten](/docs/operations/oidc-setup).

## Beheer

### Hoe geef ik iemand toegang?

Maak met de beheer-CLI op de server een account en rechten aan. De app toont toegang, maar wijzigt hem niet. Zie [Accounts en rechten](/docs/administration/accounts-and-access).

### Hoe maak ik van een bestaand account een beheerder?

Dat kan niet. De beheerdersvlag wordt gezet als je het account aanmaakt met `account admin`. Maak in plaats daarvan een apart beheerdersaccount.

### Iemand is zijn accountsleutel kwijt. Wat nu?

Vervang hem: `node registry/cli.mjs account rotate NAME` zet de sleutel uit `ARSENAL_ACCOUNT_KEY`. Geef de nieuwe sleutel door via je secretmanager. Zie [Toegangstokens](/docs/administration/access-tokens).

### Scant Arsenal container-images op kwetsbaarheden?

Niet op de IndentiaDB-runtime. Tags tonen inventarisbewijs dat voor hun digest is gepubliceerd. Zie [Toeleveringsketen](/docs/supply-chain/index).

## Arsenal draaien

### `/readyz` geeft 503 op een nieuwe installatie. Wat is er mis?

Waarschijnlijk niets: op een tenant zonder accounts blijft `/readyz` op `503` staan. Maak het eerste beheerdersaccount met `node registry/cli.mjs account admin`. Blijft het misgaan, controleer dan of IndentiaDB bereikbaar is. Zie [Health checks en logs](/docs/operations/health-and-logs).

### Waar staan mijn gegevens?

Records staan in IndentiaDB onder je tenant. De inhoud van bestanden staat in de blobmap (`ARSENAL_BLOB_ROOT`), en modelbestanden in SeaweedFS als je `ARSENAL_MODEL_STORAGE=seaweedfs` instelt. Maak van alles een back-up. Zie [Opslag en back-up](/docs/operations/storage-and-backup).

### Waarom kan ik de API niet vanaf een andere machine bereiken?

De API luistert alleen op `127.0.0.1`. Zet er een reverse proxy met TLS voor. Zie [TLS en reverse proxy](/docs/operations/tls-and-reverse-proxy).

### Welke runtime draait mijn server?

Dat zie je aan de zijbalk. De IndentiaDB-runtime toont de groepen Registry, Containers, Operaties en Identiteit. Je kunt ook `GET /api/v1/auth/me` aanroepen: de IndentiaDB-runtime antwoordt met `"runtime": "indentiadb"`.
