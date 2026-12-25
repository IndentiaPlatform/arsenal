---
title: Inloggen
description: Inloggen met een identiteitsprovider, je organisatieaccount of een Arsenal-account, en weer uitloggen.
order: 1
---

# Inloggen

Voor elke pagina van Arsenal moet je ingelogd zijn. Heb je geen sessie, dan stuurt Arsenal je naar de inlogpagina op `/login` en brengt je daarna terug naar de pagina die je opvroeg.

## De inlogpagina

De pagina heet **Inloggen bij Arsenal**. Afhankelijk van de server zijn er tot drie manieren om binnen te komen:

- **Inloggen met** gevolgd door de naam van de provider: één knop per ingeschakelde OpenID Connect- of SAML-provider. Dit is de gewone route als je organisatie single sign-on gebruikt.
- **Inloggen via je organisatie**: alleen op installaties achter de Indentia-gateway. Daar probeert Arsenal je eerst automatisch aan te melden met het account dat je al gebruikt; deze knop probeert dat opnieuw.
- **Gebruikersnaam** en **Wachtwoord**: een Arsenal-account. Onder de providerknoppen staat dit deel aangekondigd met **of gebruik een Arsenal-account**.

**Onthoud mij** bewaart je gebruikersnaam op dit apparaat voor de volgende keer. Je blijft er niet langer door ingelogd.

Antwoordt de server niet, dan ligt de melding **Arsenal is niet beschikbaar** over de pagina en blijft Arsenal het opnieuw proberen. Inloggen werkt weer zodra de service terug is.

### Alleen single sign-on

Een beheerder kan de pagina alleen single sign-on laten aanbieden (**Beheer › Identiteitsproviders › Inlogpagina**):

- **SSO-knoppen en inlogformulier**: alles hierboven. Dit is de standaard.
- **Alleen SSO-knop**: de pagina toont de providerknoppen, zonder gebruikersnaam en wachtwoord.
- **Direct naar SSO**: er is geen inlogpagina; Arsenal stuurt je meteen naar de identiteitsprovider. Na het uitloggen toont de pagina **Je bent uitgelogd.** en een knop, zodat je niet meteen weer wordt ingelogd.

Deze modi gelden alleen zolang er een OpenID Connect- of SAML-provider actief is; anders toont de pagina het formulier. Open `/login?local` voor de volledige pagina met formulier, welke modus ook is ingesteld. Beheerders gebruiken dat als de identiteitsprovider onbereikbaar is. De instelling bepaalt alleen wat de pagina toont: of een Arsenal-account met een wachtwoord mag inloggen, beslist de server.

## Inloggen met een identiteitsprovider

1. Open Arsenal. Je komt op **Inloggen bij Arsenal**.
2. Kies **Inloggen met** en de naam van je provider.
3. Log in bij je identiteitsprovider, inclusief een eventuele tweede factor die hij vraagt.
4. Arsenal brengt je terug naar de pagina waar je begon.

Je beheerder bepaalt welke providers er zijn en of een eerste aanmelding een Arsenal-account aanmaakt. Op de native backend laat een provider alleen mensen binnen van wie de identiteit al gekoppeld is aan een bestaand, actief Arsenal-account; de groepen en het e-mailadres van de provider maken je nooit beheerder.

## Inloggen met een Arsenal-account

1. Vul je **Gebruikersnaam** en **Wachtwoord** in.
2. Kies **Inloggen**.
3. Gebruikt je account tweestapsverificatie, dan zie je **Tweede factor vereist**. Vul bij **Verificatiecode** de code uit je authenticator-app of een van je back-upcodes in en kies **Verifiëren**.

Op de native backend is de gebruikersnaam je accountnaam en het wachtwoord de **accountsleutel** die je beheerder heeft uitgegeven, geen persoonlijk wachtwoord.

### Tweestapsverificatie instellen bij het inloggen

Op de compatibiliteitsbackend kan een beheerder tweestapsverificatie verplichten. De eerste keer dat je inlogt, toont Arsenal dan een geheime sleutel en een `otpauth`-URI om aan je authenticator-app toe te voegen. Vul de 6-cijferige code in om af te ronden en bewaar de back-upcodes die volgen: je ziet ze maar één keer.

> **Let op:** Deze schermen zijn alleen in het Engels, ook als de app op Nederlands staat.

## Ingelogd blijven

Arsenal verlengt je sessie op de achtergrond zolang de app open staat. Op de native backend duurt een sessie 15 minuten en wordt die verlengd tot acht uur na het inloggen; daarna log je opnieuw in. Daar beëindigen het uitschakelen van je account, het vervangen van je sleutel of het wijzigen van je rechten ook bestaande sessies.

## Uitloggen

Open het gebruikersmenu (je initialen, rechtsboven) en kies **Uitloggen**. Arsenal beëindigt de sessie op de server en brengt je terug naar de inlogpagina. Achter de Indentia-gateway logt Arsenal je na het uitloggen niet meteen weer in.

## Als inloggen mislukt

| Melding | Wat je doet |
|---|---|
| **Inloggen niet gelukt** met **Inloggen mislukt: …** | Controleer gebruikersnaam en wachtwoord of sleutel. Na herhaalde mislukte pogingen word je een tijd geremd. |
| **SSO-providers konden niet worden geladen.** | De lijst met providers kon niet worden opgehaald. Kies **Opnieuw**, of log in met een Arsenal-account. |
| **Alleen voor beheerders** op een pagina | Je bent ingelogd, maar de pagina vraagt beheerdersrechten. Vraag een beheerder. |

Identiteitsproviders worden door beheerders ingesteld; zie [Beheer](/docs/administration/index).
