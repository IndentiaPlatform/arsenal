---
title: Mijn toegang
description: De pagina waar elke ingelogde gebruiker het eigen account, de rol en de repositoryrechten bekijkt.
order: 4
---

# Mijn toegang

Elke ingelogde gebruiker kan **Mijn toegang** openen via `/profile`. Op de IndentiaDB-runtime vind je de pagina in de groep **Identiteit** in de zijbalk, of via de knop **Mijn toegang** op de pagina **Artefacten**.

## Wat de pagina laat zien

De pagina leest `GET /api/v1/me` en toont twee panelen.

| Paneel | Veld | Betekenis |
| --- | --- | --- |
| **Account** | **Gebruiker** | Je accountnaam. Je kunt hem kopiëren. |
| **Account** | **Rol** | **Beheerder** of **Gebruiker**. |
| **Rechten** | één regel per repository | De repositorynaam met de acties, bijvoorbeeld `read · write`. |

Beheerders zien **Volledige toegang tot alle repositories** in plaats van een lijst. Een gebruiker zonder rechten ziet **Geen repositoryrechten**.

De pagina is alleen-lezen. Vraag een beheerder als je rechten anders moeten. De webclient gebruikt dezelfde gegevens om te bepalen welke acties hij aanbiedt: het formulier **Upload** verschijnt alleen als je op minstens één repository `write` hebt, en **Verwijderen** staat alleen bij bestanden in repositories waar je `delete` hebt. De server controleert elk verzoek opnieuw; een verborgen knop is dus nooit de enige bescherming.

> **Let op:** Rechten gaan direct in. Wijzigt een beheerder ze terwijl je bent ingelogd, dan stopt je huidige sessie en log je opnieuw in.

## Op de legacy-compatibiliteitsbackend

Op de legacy-backend is `/profile` de pagina **Profiel** (in het gebruikersmenu heet die **Profiel bewerken**). Je ziet daar:

- **Account**: **Gebruikersnaam**, **Weergavenaam**, **E-mail** en of je **Beheerder** bent. Naam en e-mail worden door een beheerder beheerd.
- **Wachtwoord wijzigen**, met daaronder de verloopregel van de server.
- **Identiteitstokens**: tokens die namens jou werken, voor clients en scripts, aanmaken en bekijken.
- Tweestapsverificatie (TOTP): inschakelen met een authenticator-app en back-upcodes, of uitschakelen.

Het gebruikersmenu biedt op die backend ook **Token genereren**, **Toegangstokens** en **Instellen**.
