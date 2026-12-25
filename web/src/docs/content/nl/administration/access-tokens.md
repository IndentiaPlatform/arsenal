---
title: Toegangstokens
description: Hoe clients zich aanmelden met accountsleutels op de IndentiaDB-runtime, en hoe toegangstokens en hun verloop werken op de legacy-backend.
order: 3
---

# Toegangstokens

## Op de IndentiaDB-runtime

De native runtime kent geen apart tokentype en geen tokenscherm. Scripts, CI-jobs en pakketclients melden zich aan met een **accountnaam en accountsleutel**. Maak per integratie een eigen account aan, met alleen de rechten die het nodig heeft (zie [Accounts en rechten](/docs/administration/accounts-and-access)).

### Hoe je de sleutel meestuurt

| Onderdeel | Inloggegevens |
| --- | --- |
| `/api/v1/...`, bestandsoverdracht en zoeken | `Authorization: Bearer NAAM:SLEUTEL` |
| OCI-distributie onder `/v2/` | HTTP Basic met de accountnaam als gebruiker en de sleutel als wachtwoord, bijvoorbeeld via `docker login` |
| Hugging Face-client onder `/huggingface/` | De sleutel als `HF_TOKEN`, zie [Modellen](/docs/models/index) |
| Browser | Inloggen op `/login` met accountnaam en sleutel; de sessie staat in een cookie |

### Verloop en rotatie

Accountsleutels verlopen niet vanzelf. Plan de rotatie zelf:

1. Genereer een nieuwe willekeurige sleutel.
2. Draai `node registry/cli.mjs account rotate NAAM` met de nieuwe sleutel in `ARSENAL_ACCOUNT_KEY`.
3. Pas de client aan. De oude sleutel werkt direct niet meer en lopende browsersessies van het account stoppen.

Wil je de toegang intrekken, draai dan `account disable NAAM`.

> **Let op:** De server weigert een sleutel korter dan 43 tekens of met tekens buiten base64url. Een uitgeschakeld account of een verkeerde sleutel geeft `401`; een ontbrekend recht geeft `403`.

## Op de legacy-compatibiliteitsbackend

### Het scherm Toegangstokens

Beheerders openen **Toegangstokens** via `/admin/tokens`. Andere gebruikers die `/tokens` openen, zien hun eigen tokens; beheerders gaan door naar de beheerlijst.

De lijst toont **Subject**, **Omschrijving**, **Scope**, **Project en rol**, **Uitgegeven**, **Verloopt** en **Laatst gebruikt**. Je kunt:

- **Token maken** met een **Tokenscope**: **Gebruiker**, **Beheerder**, **Groepen** of **Projectrol**, plus **Verloopt na**, **Vernieuwbaar** en optioneel een **Audience**.
- Eén of meer tokens intrekken. Clients die ze gebruiken, worden vanaf het volgende verzoek geweigerd.
- **Een token intrekken op zijn waarde** als je alleen het token zelf hebt, bijvoorbeeld uit een script.

Bij **Verloopt na** kies je onder meer **Standaard van de server** of **Nooit**. Het label toont de standaard van de server, bijvoorbeeld **Standaard van de server (nooit)**.

### Identiteitstokens op het profiel

Elke gebruiker kan op het eigen profiel (`/profile`) **Identiteitstokens** maken. Die werken namens de gebruiker, met diens rechten en de standaardlevensduur van de server.

### Verloopbeleid

De legacy-backend kan afdwingen dat nieuwe API-tokens verlopen. Het beleid staat standaard uit en geldt alleen bij het aanmaken van een token; bestaande tokens laat het nooit achteraf verlopen. Beheerders lezen en wijzigen het via `GET` en `PUT /api/v1/admin/settings/token-policy`. Een beheerder kan het ook vastzetten met omgevingsvariabelen:

| Variabele | Betekenis |
| --- | --- |
| `API_TOKEN_EXPIRATION_REQUIRED` | `true` of `false`; zetten pint het beleid vast en maakt de API alleen-lezen |
| `API_TOKEN_EXPIRATION_DAYS_MIN` | Minimaal geaccepteerde looptijd in dagen |
| `API_TOKEN_EXPIRATION_DAYS_MAX` | Maximaal geaccepteerde looptijd in dagen |
| `API_TOKEN_EXPIRATION_DAYS_DEFAULT` | Looptijd als het verzoek er geen opgeeft, of `none` om zulke verzoeken te weigeren |
| `API_TOKEN_EXPIRATION_INCLUDE_SERVICE_ACCOUNTS` | `true` laat het beleid ook gelden voor tokens van serviceaccounts |

Aanmeldingen in de browser gebruiken op de legacy-backend kortlevende toegangstokens; `JWT_ACCESS_TOKEN_EXPIRY_MINUTES` bepaalt hun levensduur (standaard 30 minuten).
