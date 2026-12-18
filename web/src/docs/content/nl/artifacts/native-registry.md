---
title: Bestanden op de native backend
description: Bestanden zoeken, uploaden, downloaden en verwijderen op de native IndentiaDB-backend, en wat elke bestandsstatus betekent.
order: 7
---

# Bestanden op de native backend

Op de native IndentiaDB-backend is de pagina **Artefacten** (`/`) een overzicht van je bestanden waarin zoeken voorop staat. Er is geen mappenboom, geen uploadvenster, er zijn geen eigenschappen en er is geen pakketoverzicht. Deze pagina beschrijft wat er wel is.

Hoe je ziet op welke backend je zit, lees je in [Backends en opslag](/docs/concepts/backends-and-storage).

## Een bestand zoeken

De kaart **Bestand zoeken** heeft drie velden.

| Veld | Wat je invult |
|---|---|
| **Zoekmethode** | **Bestandsnaam** zoekt een naam met de jokertekens `*` en `?`, bijvoorbeeld `*.zip`. De zoekterm mag geen `/` bevatten. **Pad of SHA-256** zoekt op een deel van een pad, of op een volledige SHA-256-digest. |
| **Zoekterm** | Het naampatroon, het stuk pad of de digest. Hoogstens 512 tekens. |
| **Repository** | Een repositorysleutel, of leeg voor **Alle repositories**. |

Kies **Zoeken**. Je ziet alleen bestanden in repository's die je mag lezen. Beheerders zien alle repository's.

In de methode **Pad of SHA-256** zonder repository geeft Arsenal hoogstens 50 treffers, en meldt het **Eerste 50 resultaten. Verfijn de zoekterm.** als je die grens haalt. Een enkel woord van 4 tot 32 letters en cijfers vindt ook paden met één typefout erin.

Het zoekveld in de kopbalk (**Zoek een pad of SHA-256…**) doet dezelfde zoekopdracht op pad of digest, vanaf elke pagina.

Boven de resultaten vatten vier getallen de treffers samen: **Gevonden**, **Repositories**, **Bestandsgrootte** en **Afgekeurd**.

## De resultaten lezen

De tabel **Bestanden** toont **Repository**, **Pad**, **Bytes**, **Status** en **Acties**. Open de regel **SHA-256** onder een pad om de volledige digest te zien.

De status komt van de quarantainestatus van het bestand:

| Status | Betekenis | Te downloaden |
|---|---|---|
| `unscanned` | Geüpload, wacht op een scanbesluit. | Nee |
| `clean` | Gescand en schoon bevonden. | Ja |
| `released` | Een operator heeft het vrijgegeven. | Ja |
| `rejected` | Een operator heeft het afgekeurd. | Nee |
| `not_quarantined` | Geïmporteerd uit een andere bron; te downloaden zodra de kopie tegen de SHA-256 is gecontroleerd. | Alleen als gecontroleerd |
| `deleted` | Verwijderd; het pad blijft bestaan als grafsteen. | Nee |

Download je een bestand dat niet te downloaden is, dan krijg je *niet gevonden*, ook als de rij een knop **Download** toont.

## Een bestand downloaden

Kies **Download** in de rij. Arsenal controleert de opgeslagen bytes tegen de SHA-256 voordat er iets wordt verstuurd. Kloppen ze niet, dan mislukt de download in plaats van dat je een beschadigd bestand krijgt.

Vanuit een script stuur je je login en API-sleutel mee als bearer-token:

```sh
curl -fSL -H "Authorization: Bearer $ARSENAL_LOGIN:$ARSENAL_KEY" \
  -o demo.bin "https://arsenal.example.com/artifactory/libs/example/demo.bin"
```

> **Let op:** Houd `ARSENAL_KEY` buiten scripts en repository's. Laad de sleutel uit je secretsmanager op het moment dat het commando draait.

## Een bestand uploaden

De kaart **Upload** verschijnt als je beheerder bent of het recht `write` hebt op minstens één repository.

1. Vul de sleutel in bij **Repository**.
2. Vul eventueel een **Doelpad** in. Laat het leeg om de bestandsnaam te gebruiken.
3. Kies het **Bestand** en kies **Upload**.

Je browser berekent eerst de SHA-256 van het bestand en uploadt het daarna met die digest. De server controleert de digest en de lengte en weigert de upload als een van beide afwijkt.

Regels:

- Een bestand is hoogstens 1 GiB.
- Een pad dat al bestaat kun je niet overschrijven; de upload mislukt met een conflict.
- Paden mogen geen `\`, lege delen, `.` of `..` bevatten.

Is de upload gelukt, dan zie je het pad, **Wacht op scan** en de digest. Het bestand blijft `unscanned` en niemand kan het downloaden tot het is vrijgegeven.

Vanuit een script heeft de upload de lengte en de SHA-256-header nodig:

```sh
sha=$(shasum -a 256 demo.bin | cut -d' ' -f1)
curl -fS -X PUT -H "Authorization: Bearer $ARSENAL_LOGIN:$ARSENAL_KEY" \
  -H "X-Checksum-Sha256: $sha" --data-binary @demo.bin \
  "https://arsenal.example.com/artifactory/libs/example/demo.bin"
```

## Een upload vrijgeven of afkeuren

In de webapp is er geen knop om een bestand vrij te geven of af te keuren. Een operator legt het besluit vast met de opdrachtregeltool op de server. Vraag het je beheerder, of zie [Operatie](/docs/operations/index).

## Een bestand verwijderen

**Verwijderen** verschijnt in een rij als je het recht `delete` hebt op die repository en de rij een digest toont. Bevestig het venster. Arsenal stuurt de digest mee, dus je kunt alleen precies de versie verwijderen die je zag; heeft iemand het bestand intussen vervangen, dan mislukt het verwijderen.

Een verwijderd bestand verdwijnt uit zoekresultaten en downloads. Het pad blijft als grafsteen bestaan, en de bytes komen niet vrij op de schijf.

## Een taak starten voor een bestand

Beheerders zien **Taak** naast bestanden met een digest. Die opent [Taken](/admin/jobs) met de repository, het pad en de digest al ingevuld, bijvoorbeeld om een integriteitscontrole in de wachtrij te zetten. Zie [Beheer](/docs/administration/index).

## Je toegang bekijken

**Mijn toegang** (de knop bovenaan de pagina, of `/profile`) toont je gebruiker, je rol en per repository de acties die je mag doen: `read`, `write` en `delete`. Beheerders zien *Volledige toegang tot alle repositories*. Rechten worden op de server beheerd, niet in de webapp.
