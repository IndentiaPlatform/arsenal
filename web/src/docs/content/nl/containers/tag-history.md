---
title: Taghistorie en terugzetten
description: Elke wijziging van elke tag bekijken en een tag terugzetten op een eerder image.
order: 6
---

# Taghistorie en terugzetten

Arsenal legt elke tagwijziging vast: welke tag, waar hij eerst naar wees, waar hij nu naar wijst, wie het deed en wanneer. Het tabblad **Taghistorie** toont die gegevens, nieuwste eerst, en laat je een tag terugzetten op een eerdere digest.

## De historie lezen

| Kolom | Betekenis |
| --- | --- |
| Tijd | Wanneer de wijziging plaatsvond |
| Tag | De gewijzigde tag |
| Actie | Wat er gebeurde, bijvoorbeeld **Push**, **Tag ingesteld**, **Tag verwijderd**, **Teruggezet**, **Gekopieerd**, **Tags gespiegeld** of **Opgeschoond** |
| Vorige digest | Waar de tag eerst naar wees, of `—` bij een nieuwe tag |
| Nieuwe digest | Waar de tag nu naar wijst, of `—` als hij is verwijderd |
| Account | Wie de wijziging deed |
| Herstellen | Knop **Terugzetten**, als terugzetten mogelijk is |

Met **Zoek in taghistorie** filter je op tag, digest of account.

De historie bevat wijzigingen via de webapp, de register-API, builds, retentie en spiegeling. Een gewijzigde vervaldatum of bescherming is geen tagverplaatsing; die zie je in het [gebruikslog](/docs/containers/activity-and-logs), niet hier.

## Een tag terugzetten

1. Open **Taghistorie** en zoek de regel met de digest die je terug wilt.
2. Kies **Terugzetten** en bevestig.

De tag wijst daarna naar de nieuwe digest van die regel. Bij een regel waarin de tag is verwijderd, wijst hij naar de digest die de tag vóór het verwijderen had. Het terugzetten wordt vastgelegd als nieuwe regel **Teruggezet**, zodat je het op dezelfde manier ongedaan kunt maken.

Terugzetten wist ook een eventuele vervaldatum van de tag.

**Terugzetten** staat er alleen als:

- je **Schrijven** hebt en de repository niet alleen-lezen is,
- de tag niet beschermd is,
- de tag niet al zonder vervaldatum naar die digest wijst.

## Verouderde wijzigingen

Elke wijziging in de webapp gaat mee met de versie van de organisatiegegevens die je pagina had geladen. Heeft iemand anders de organisatie intussen gewijzigd, dan weigert Arsenal je wijziging met "Naam in gebruik, tag beschermd of gegevens gewijzigd. Controleer en probeer opnieuw." en laadt de gegevens opnieuw. Bekijk de nieuwe stand en probeer het dan nog eens, als de wijziging nog steeds zinvol is.

Zo overschrijven twee mensen niet ongemerkt elkaars tagwijzigingen.
