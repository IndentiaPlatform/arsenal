---
title: Identiteitsproviders
description: Hoe aanmelden met OpenID Connect werkt in Arsenal en wat het scherm Identiteitsproviders laat zien.
order: 1
---

# Identiteitsproviders

Arsenal kan mensen laten inloggen via een OpenID Connect-issuer (OIDC), zoals ZITADEL of Keycloak. Hoe je dat inricht, hangt af van de runtime.

## Op de IndentiaDB-runtime

De native runtime ondersteunt **één issuer per instantie**. De serverbeheerder stelt die in met omgevingsvariabelen; in de browser valt niets te bewerken. De volledige procedure staat bij [OIDC inrichten](/docs/operations/oidc-setup).

### Het scherm Identiteitsproviders

Open **Identiteitsproviders** via `/admin/oidc` (alleen voor beheerders). Je ziet:

- **OpenID Connect**: de naam van de geconfigureerde provider met **Geconfigureerd**, of **Geen provider geconfigureerd**.
- **Redirect URI**: het exacte callbackadres dat je bij de issuer registreert, bijvoorbeeld `https://registry.example.org/api/v1/auth/sso/oidc/callback`.

Het scherm is alleen-lezen. Het meldt dat deze runtime bestaande accounts gebruikt en dat de beheerder de issuer, client en accountkoppelingen op de server instelt.

### Hoe aanmelding aan accounts wordt gekoppeld

Op deze runtime maakt OIDC nooit accounts aan. De beheerder legt per issuer vast welk OIDC-subject (de onveranderlijke `sub`-claim) bij welk bestaand Arsenal-account hoort. Bij het inloggen:

1. controleert Arsenal het ID-token (handtekening RS256 of ES256, nonce, audience, issuer en PKCE S256);
2. zoekt Arsenal het subject op in de koppelingen voor precies die issuer;
3. start Arsenal een sessie voor het gekoppelde account, als dat bestaat en actief is.

Een onbekend subject, een uitgeschakeld account of een mislukte controle eindigt op `/callback?error=access_denied` en daarna op de inlogpagina.

> **Let op:** Geen enkele claim van de issuer (e-mail, naam, groepen) geeft rechten. Beheerdersstatus en repositoryrechten komen altijd uit het Arsenal-account. Stel meerfactorauthenticatie in bij de issuer.

### Tijden en sessies

- Een aanmeldpoging en de eenmalige state verlopen na vijf minuten, met nog één minuut voor het inwisselen van de code.
- De lopende aanmelding staat in het geheugen van het serverproces. Laat één aanmelding op dezelfde instantie lopen; na een herstart begint de gebruiker opnieuw.
- Na het inloggen gelden de gewone sessieregels: een sessie duurt 15 minuten, wordt automatisch verlengd zolang de pagina open is en eindigt uiterlijk acht uur na het inloggen.
- Een gewijzigde koppeling geldt alleen voor latere aanmeldingen. Wil je lopende sessies beëindigen, schakel dan het account uit of roteer de sleutel (zie [Accounts en rechten](/docs/administration/accounts-and-access)).

### Inloggen

Is er een provider ingesteld, dan toont de inlogpagina `/login` een knop **Inloggen met** gevolgd door de providernaam, boven het formulier voor accountnaam en sleutel. Zonder provider zie je alleen het formulier.

## Op de legacy-compatibiliteitsbackend

De legacy-backend beheert providers in de browser. Het scherm **Identiteitsproviders** op `/admin/oidc` biedt dan:

- **Provider toevoegen**, met **Sjabloon** (OpenID Connect, ZITADEL of Keycloak), **Weergavenaam**, **Issuer URL**, **Client ID**, **Client secret** of **Publieke client met PKCE**, **Scopes** (standaard `openid profile email`) en **PKCE (S256)**.
- **Gebruikers automatisch aanmaken** om accounts aan te maken bij de eerste aanmelding.
- Onder **Claims en groepen**: `username_claim`, `email_claim`, `groups_claim` en **Groepslidmaatschappen synchroniseren**.
- Per provider: **Provider bewerken**, **Inschakelen** of **Uitschakelen**, **Groep voorbereiden** (bij groepssynchronisatie) en **Verwijderen**.

Nieuwe providers starten uitgeschakeld. Laat je bij bewerken het geheim leeg, dan blijft het opgeslagen geheim staan; overschakelen naar een publieke client wist het. Houd een werkende lokale beheerderssessie aan tot een testaanmelding lukt. In een Stack-build slaat `/login?local=1` de automatische aanmelding via de gateway over, zodat je met het formulier kunt testen.
