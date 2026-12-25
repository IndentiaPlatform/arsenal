---
title: OIDC inrichten
description: Eén OpenID Connect-issuer, zoals ZITADEL of Keycloak, koppelen aan de IndentiaDB-runtime en de gebruikers aan Arsenal-accounts binden.
order: 5
---

# OIDC inrichten

De IndentiaDB-runtime accepteert één OpenID Connect-issuer per instantie. De issuer stelt vast wie iemand is; Arsenal bepaalt wat die persoon mag. Er wordt geen account automatisch aangemaakt en geen enkele claim geeft rechten.

## Voordat je begint

- Arsenal draait achter HTTPS op het publieke origin (zie [TLS en reverse proxy](/docs/operations/tls-and-reverse-proxy)).
- De server kan de issuer via HTTPS bereiken.
- Je hebt een werkend beheerdersaccount met sleutel, zodat je nog kunt inloggen als OIDC niet werkt.

## 1. Een client registreren bij de issuer

Maak een OpenID Connect-client aan voor de authorization code flow, met precies deze redirect-URI:

```text
https://registry.example.org/api/v1/auth/sso/oidc/callback
```

Vervang het origin door je `AK_EXTERNAL_URL`. Het scherm **Identiteitsproviders** (`/admin/oidc`) toont de URI die de webclient verwacht.

Kies één type client:

| Type client | Instellingen in Arsenal |
| --- | --- |
| Vertrouwelijk (met geheim) | `OIDC_CLIENT_SECRET`. Het geheim gaat standaard mee via HTTP Basic; zet `OIDC_TOKEN_AUTH_METHOD=client_secret_post` als de issuer het in de body verwacht. |
| Publiek (zonder geheim) | `OIDC_PKCE_ENABLED=true`. Zonder die instelling start de server niet. |

Arsenal gebruikt altijd PKCE met S256 en vraagt de scope `openid` aan. ID-tokens moeten zijn ondertekend met RS256 of ES256.

Voorbeelden van issuers:

- Keycloak: de issuer van de realm, bijvoorbeeld `https://sso.example.org/realms/engineering`.
- ZITADEL: de issuer van de instantie, bijvoorbeeld `https://auth.example.org`.

Vul de issuer exact in zoals de issuer hem in zijn discoverydocument noemt, zonder `/.well-known/openid-configuration`.

## 2. De Arsenal-accounts aanmaken of kiezen

Iedereen die via OIDC inlogt, heeft een bestaand, actief Arsenal-account met de juiste rechten nodig. Maak die aan met de operator-CLI (zie [Accounts en rechten](/docs/administration/accounts-and-access)). De CLI vraagt bij het aanmaken om een sleutel; die hoef je niet uit te delen.

Zoek daarna per persoon het **subject** (`sub`-claim) op bij de issuer. Gebruik het onveranderlijke subject-ID, geen e-mailadres of gebruikersnaam.

## 3. Arsenal configureren

Zet de variabelen op het API-proces en herstart het. Hieronder staan alleen niet-geheime waarden; geef `OIDC_CLIENT_SECRET` mee via je secretmanager.

```sh
export AK_EXTERNAL_URL=https://registry.example.org
export OIDC_NAME=Keycloak
export OIDC_ISSUER=https://sso.example.org/realms/engineering
export OIDC_CLIENT_ID=arsenal
export OIDC_PKCE_ENABLED=true
export ARSENAL_OIDC_BINDINGS='{"https://sso.example.org/realms/engineering":{"<subject-id>":"reader","<ander-subject-id>":"operator"}}'
```

`ARSENAL_OIDC_BINDINGS` is ingedeeld per issuer. De server gebruikt alleen de regel voor precies de `OIDC_ISSUER` en start niet als die ontbreekt of leeg is. Gebruikt de issuer een private CA, zet dan `ARSENAL_OIDC_CA_FILE` op een PEM-bundel.

## 4. Testen

1. Open `/admin/oidc` en controleer dat de provider op **Geconfigureerd** staat.
2. Open `/login` in een privévenster en kies **Inloggen met** plus de providernaam.
3. Log in als gekoppelde gebruiker en bekijk **Mijn toegang**.
4. Log in als gebruiker van de issuer die niet gekoppeld is. Je hoort terug te komen op de inlogpagina.
5. Controleer dat de issuer meerfactorauthenticatie afdwingt, want Arsenal voegt die zelf niet toe.

## Problemen oplossen

| Symptoom | Waarschijnlijke oorzaak |
| --- | --- |
| Server start niet: `Missing exact OIDC_ISSUER binding` | De koppelingen bevatten geen sleutel die teken voor teken gelijk is aan `OIDC_ISSUER`. |
| Server start niet: `A public OIDC client requires explicit OIDC_PKCE_ENABLED=true` | Geen clientgeheim en PKCE niet ingeschakeld. |
| Server start niet: `Expected an HTTPS URL without user info, query or fragment` | `OIDC_ISSUER` of `AK_EXTERNAL_URL` is geen kale HTTPS-URL. |
| De inlogknop geeft `502` | Discovery mislukt: de issuer is onbereikbaar, het certificaat wordt niet vertrouwd of een endpoint is geen HTTPS. Discoveryresultaten worden vijf minuten bewaard. |
| Na de issuer terug op de inlogpagina | Subject niet gekoppeld, account uitgeschakeld, tokencontrole mislukt of de poging duurde langer dan vijf minuten. |
| Na een herstart terug op de inlogpagina | Lopende aanmeldingen staan in het geheugen. Begin opnieuw. |
| `429` op de inlogknop | Er lopen meer dan 2.048 aanmeldingen tegelijk. |

## Legacy-compatibiliteitsbackend

De legacy-backend ondersteunt meerdere providers, beheerd in de browser, plus LDAP en SAML. Hij kan bij het starten ook één provider uit omgevingsvariabelen overnemen. Die inrichting gaat niet mee: de IndentiaDB-runtime importeert geen providerinstellingen, wachtwoorden of MFA-registraties.
