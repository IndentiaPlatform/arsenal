---
title: Accounts en rechten
description: Accounts aanmaken, repositoryrechten instellen, sleutels roteren en accounts uitschakelen op de IndentiaDB-runtime, plus de gebruikersschermen van de legacy-backend.
order: 2
---

# Accounts en rechten

## Op de IndentiaDB-runtime

De native runtime heeft in de webclient geen editor voor gebruikers, groepen, rollen of permissies. Een beheerder regelt accounts met de Node.js-operator-CLI in `registry/cli.mjs`. Die schrijft dezelfde IndentiaDB-records die de server leest.

### Het toegangsmodel

Elk account heeft:

| Veld | Betekenis |
| --- | --- |
| Naam | De login. Letters, cijfers en `@ . _ + -`, maximaal 255 tekens, beginnend met een letter, cijfer of underscore. |
| Actief | Alleen actieve accounts kunnen inloggen of de API gebruiken. |
| Beheerder | Rechten op de hele instantie: elke repository, Taken, Toeleveringsketen, beheer van de Modelhub en het aanmaken van organisaties. |
| Rechten | Een lijst repositories met de acties `read`, `write` en `delete`. |
| Sleutelverifier | Een SHA-256-verifier van de accountsleutel, gebonden aan de tenant en de login. De sleutel zelf wordt nooit opgeslagen. |

De server leest het account bij elk verzoek. Een wijziging van rechten, een rotatie of het uitschakelen werkt direct en maakt bestaande browsersessies van dat account ongeldig.

### Accountsleutels

Een account logt in met een willekeurig gegenereerde **accountsleutel**, niet met een zelfbedacht wachtwoord. Genereer minstens 32 willekeurige bytes en codeer ze als base64url zonder opvulling (43 tot 128 tekens uit `A-Z a-z 0-9 - _`).

De CLI leest de sleutel uit de omgevingsvariabele `ARSENAL_ACCOUNT_KEY`, nooit uit een argument. Geef hem alleen mee aan het commando dat hem instelt en houd hem buiten de omgeving van de API en de worker.

### CLI-commando's

Draai elk commando met dezelfde `ARSENAL_TENANT`, `INDENTIADB_URL` en `INDENTIADB_TOKEN` als de server. Geef geheimen mee via je secretmanager, zodat ze niet in een bestand of je shellgeschiedenis belanden.

| Commando | Wat het doet |
| --- | --- |
| `node registry/cli.mjs account admin NAAM` | Maakt een actieve beheerder met de sleutel uit `ARSENAL_ACCOUNT_KEY`. Gebruik dit voor de eerste beheerder. |
| `node registry/cli.mjs account create NAAM` | Maakt een actief account zonder beheerdersrechten en zonder repositoryrechten, met de sleutel uit `ARSENAL_ACCOUNT_KEY`. |
| `node registry/cli.mjs account permissions NAAM BESTAND.json` | Vervangt de rechten van het account door de volledige lijst in het bestand. |
| `node registry/cli.mjs account show NAAM` | Toont status, beheerdersvlag, rechten en, bij geïmporteerde accounts, de brongegevens. |
| `node registry/cli.mjs account rotate NAAM` | Stelt een nieuwe sleutel in uit `ARSENAL_ACCOUNT_KEY` en activeert het account. |
| `node registry/cli.mjs account disable NAAM` | Deactiveert het account en verwijdert de sleutelverifier. |
| `node registry/cli.mjs account restore-admin NAAM` | Herstelt beheerdersrechten voor een geïmporteerd, nog inactief account dat in het bronsysteem actief beheerder was. |
| `node registry/cli.mjs account revoke-group NAAM GROEP_UUID` | Verwijdert de rechten die een geïmporteerd account van één brongroep heeft geërfd. |

Een rechtenbestand bevat de volledige gewenste set, bijvoorbeeld:

```json
[
  { "repository": "libs", "actions": ["read", "write"] },
  { "repository": "models", "actions": ["read"] }
]
```

Repositories die je weglaat, verliezen hun rechten. Een lege lijst `[]` verwijdert alle rechten. Houd het bestand privé.

> **Let op:** De beheerdersvlag wordt gezet bij het aanmaken met `account admin`. Er is geen commando om een bestaand account te promoveren of terug te zetten; maak in dat geval een apart account aan.

### Geïmporteerde accounts

Stap je over van de legacy-backend, dan importeert `stage-accounts` logins, bron-ID's en onvoorwaardelijke rechten. Geïmporteerde accounts starten **uitgeschakeld en zonder beheerdersrechten**; oude wachtwoorden, sessies, SSO-koppelingen en MFA-registraties gaan niet mee. Controleer elk account met `account show` en geef daarna een sleutel uit met `account rotate`. Zie [Upgrades en migratie](/docs/operations/upgrades).

### Wat gebruikers zien

Elke gebruiker kan de eigen status en rechten bekijken bij [Mijn toegang](/docs/administration/my-access) (`/profile`). Organisatie- en repositoryrollen voor containerimages beheer je apart in de browser; zie [Containers](/docs/containers/index).

## Op de legacy-compatibiliteitsbackend

De legacy-backend heeft volledige schermen onder **Beheer**, in de groep **Identiteit en toegang**:

| Scherm | Route | Wat je kunt doen |
| --- | --- | --- |
| **Gebruikers** | `/admin/users` | **Nieuwe gebruiker**, bewerken, **Deblokkeren**, **Wachtwoord laten verlopen**, verwijderen en bulkacties zoals **Alle gebruikers deblokkeren** en **Alle wachtwoorden laten verlopen**. Per gebruiker: **Beheerder**, **Webinterface uitschakelen**, **Intern wachtwoord uitschakelen** en groepen. |
| **Groepen** | `/admin/groups` | **Nieuwe groep** met leden, **Nieuwe gebruikers automatisch toevoegen** en **Beheerdersrechten**. Groepen uit een externe realm tonen hun bron. |
| **Permissies** | `/admin/permissions` | **Nieuwe permissie** in stappen: resources (repositories met padpatronen, builds, release bundles, bestemmingen), gebruikers, groepen en een controle van de effectieve acties. |
| **Rollen** | `/admin/roles` | Vooraf gedefinieerde en eigen rollen: acties per resourcetype en per omgeving. Vooraf gedefinieerde rollen kun je niet wijzigen. |

Oude links naar `/admin/identity` openen de gebruikerslijst. Het verwijderen van een gebruiker, groep, permissie of rol vraagt om bevestiging en is niet terug te draaien.
