---
title: Registerfouten
description: De foutcodes die OCI-clients en de webapp kunnen tonen, en wat je per fout doet.
order: 11
---

# Registerfouten

De register-API geeft fouten terug in het OCI-formaat: een HTTP-status en een JSON-body met één foutcode. De melding is de standaardtekst bij die HTTP-status, in het Engels.

```json
{"errors":[{"code":"DENIED","message":"Forbidden"}]}
```

Elk antwoord van het register bevat de header `Docker-Distribution-Api-Version: registry/2.0`.

## Foutcodes van de register-API

| HTTP | Code | Gangbare oorzaken | Wat je doet |
| --- | --- | --- | --- |
| 401 | `UNAUTHORIZED` | Geen inloggegevens, verkeerd account of verkeerde sleutel, uitgeschakeld account | Log opnieuw in met een geldige accountsleutel |
| 403 | `DENIED` | Geen toegang tot de repository; pushen met alleen **Lezen**; repository is alleen-lezen, gearchiveerd of een spiegeldoel | Vraag een beheerder van de repository om toegang, of controleer de repository-instellingen |
| 404 | `MANIFEST_UNKNOWN` | Onbekende organisatie, repository, tag, digest, laag of uploadsessie; verlopen tag; push naar een repository die nog niet bestaat | Controleer de verwijzing; maak eerst de repository aan |
| 409 | `CONFLICT` | Push of wijziging op een beschermde tag; de organisatie wijzigde op hetzelfde moment; een uploadsessie die door twee verzoeken tegelijk wordt gebruikt | Vraag bij een beschermde tag een beheerder; probeer het anders opnieuw |
| 400 | `DIGEST_INVALID` | Geüploade inhoud past niet bij de digest; ongeldige digest, tagnaam of manifest; een indexregel met de verkeerde grootte; een ongeldige waarde voor `n` | Herstel het verzoek; upload opnieuw |
| 405 | `UNKNOWN` | Verwijderen op digest, een laag verwijderen, of een andere methode die het register niet ondersteunt | Verwijder tags in de webapp |
| 413 | `UNKNOWN` | Laag groter dan 1 GiB, laag groter dan het quotum, manifest groter dan 4 MiB, labels groter dan 64 KiB, organisatiemetadata groter dan 8 MiB | Maak de inhoud kleiner of verdeel hem |
| 415 | `UNKNOWN` | Mediatype van het manifest is geen OCI- of Docker schema 2-manifest of -index | Push als OCI of Docker schema 2 |
| 416 | `UNKNOWN` | Een deel begint niet waar het vorige eindigde | Vraag de huidige uploadpositie op en ga daar verder |
| 507 | `UNKNOWN` | Opslagquotum van de organisatie bereikt | Vraag een eigenaar het quotum te verhogen |
| 503 | `UNKNOWN` | Database of opslag tijdelijk niet beschikbaar | Probeer het later; meld het bij je operator als het aanhoudt |

Arsenal gebruikt `MANIFEST_UNKNOWN` voor elk "niet gevonden", ook bij lagen en uploadsessies. Clients die `BLOB_UNKNOWN` verwachten, zien de status 404, en daar handelen ze op.

Een `401`-antwoord bevat `WWW-Authenticate: Basic realm="Arsenal"`.

## Meldingen in de webapp

| HTTP | Melding |
| --- | --- |
| 400 | Controleer de invoer. |
| 403 | Geen toegang of alleen-lezen. |
| 404 | Account, tag of image niet gevonden. |
| 409 | Naam in gebruik, tag beschermd of gegevens gewijzigd. Controleer en probeer opnieuw. |
| 507 | Opslagquotum overschreden. |
| overig | Actie mislukt. Probeer opnieuw. |

Na een `409` laadt de webapp de repositorygegevens opnieuw, zodat je eerst ziet welke wijziging in de weg zat. Zie [Verouderde wijzigingen](/docs/containers/tag-history#verouderde-wijzigingen).

Foutafhandeling in de andere API's staat in de [API-naslag](/docs/reference/api).
