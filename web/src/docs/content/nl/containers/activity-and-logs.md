---
title: Activiteit, gebruikslog en meldingen
description: Activiteitsgrafieken lezen, het gebruikslog filteren en exporteren, en gebeurtenissen volgen in je browser.
order: 9
---

# Activiteit, gebruikslog en meldingen

Arsenal schrijft een gebeurtenis bij elke geslaagde registeractie en elke wijziging in de webapp, in dezelfde update die de gegevens wijzigt. Een geweigerd verzoek laat geen gebeurtenis achter; een mislukte build wordt wel als build vastgelegd. De gebeurtenissen voeden de activiteitsgrafieken, het gebruikslog en de meldingen.

## Activiteitsgrafieken

Activiteitsgrafieken staan op [Containerrepositories](/containers), op het tabblad **Activiteit** van een organisatie en op het tabblad **Activiteit** van een repository.

De strook bovenaan telt vier soorten gebeurtenissen:

| Teller | Telt |
| --- | --- |
| Pulls | Manifestdownloads op tag of digest |
| Pushes | Gepushte manifesten |
| Tagwijzigingen | Nieuwe, verplaatste, gekopieerde, verwijderde, teruggezette, beschermde, vrijgegeven en verlopende tags, plus het aantal tags per spiegelsynchronisatie |
| Builds | Uitgevoerde builds, voltooid of mislukt |

Uploads en downloads van losse lagen worden niet apart geteld.

De grafiek **Repositoryactiviteit** toont per dag één gestapelde balk. Dagen lopen in UTC.

- Kies de **Periode**: 7, 14, 30 of 90 dagen.
- Kies een balk om alleen die dag te tonen in de tellers en in **Recente activiteit**. Kies hem nog eens, of **Alle dagen**, om terug te gaan.

**Recente activiteit** toont de laatste acht gebeurtenissen van de gekozen periode. Een periode zonder gebeurtenissen toont nullen; mislukt het laden, dan zie je een foutmelding. Geen activiteit en een mislukt verzoek zien er dus nooit hetzelfde uit.

## Gebruikslog

Het gebruikslog staat op [Gebruikslog](/usage-logs) voor alles wat je kunt zien, en op het tabblad **Gebruikslog** van een organisatie of repository.

Elke rij toont de tijd, de actie, de repository (of de organisatie bij wijzigingen op organisatieniveau), het account en details zoals tag en digest.

Filteren doe je met:

- **Account, pad of digest**: vrije tekst over account, `org/repo` en details,
- **Actie**: één actie, of **Alle acties**,
- **Vanaf UTC** en **Tot en met UTC**: een datumbereik; beide datums tellen mee.

De tabel toont 50 rijen tegelijk; **Meer tonen** voegt er 50 toe.

### Exporteren

Kies **JSON** (de knop toont het aantal gevonden gebeurtenissen) om de gefilterde gebeurtenissen te downloaden als `arsenal-usage.json`. Elke gebeurtenis heeft `org`, `repo`, `actor`, `time` (milliseconden sinds 1970, UTC), `action` en `detail`.

### Wat je ziet

- Eigenaren van de organisatie en systeembeheerders zien alle gebeurtenissen van de organisatie.
- Andere accounts zien alleen gebeurtenissen van repositories die ze mogen lezen. Wijzigingen op organisatieniveau, zoals teamwijzigingen, zien ze niet.
- Arsenal laadt de laatste 2.000 gebeurtenissen per organisatie. Zijn het er meer, dan meldt de pagina "Gebaseerd op de laatste 2.000 gebeurtenissen per organisatie." Oudere gebeurtenissen blijven bewaard, maar zijn in de webapp niet te zien of te exporteren.

### Acties

| Actie | Weergave | Vastgelegd als |
| --- | --- | --- |
| `createOrg` | Organisatie aangemaakt | Een organisatie wordt aangemaakt |
| `orgSettings` | Organisatie-instellingen | Beschrijving of quotum wijzigt |
| `member` | Lidmaatschap | Een organisatierol wordt gegeven, gewijzigd of ingetrokken |
| `team` | Team aangemaakt | Een team wordt aangemaakt |
| `teamRemove` | Team verwijderd | Een team wordt verwijderd |
| `teamAdd` | Teamlid toegevoegd | Een account komt in een team |
| `teamDrop` | Teamlid verwijderd | Een account gaat uit een team |
| `createRepo` | Repository aangemaakt | Een repository wordt aangemaakt |
| `repoSettings` | Repository-instellingen | Repository-instellingen worden opgeslagen |
| `userGrant` | Accounttoegang | Een repositoryrecht van een account wijzigt |
| `teamGrant` | Teamtoegang | Een repositoryrecht van een team wijzigt |
| `archive` | Gearchiveerd | Een repository wordt gearchiveerd |
| `recover` | Hersteld | Een repository wordt hersteld |
| `upload` | Laag geüpload | Een laagupload is afgerond |
| `push` | Push | Een manifest wordt gepusht |
| `pull` | Pull | Een manifest wordt gedownload |
| `tag` | Tag ingesteld | Een tag wordt in de webapp aangemaakt of verplaatst |
| `delete` | Tag verwijderd | Een tag wordt verwijderd |
| `restore` | Teruggezet | Een tag wordt uit de historie teruggezet |
| `copy` | Gekopieerd | Een image wordt uit een andere repository gekopieerd |
| `expire` | Vervaldatum | Een vervaldatum wordt gezet of gewist |
| `protect` | Beschermd | Een tag wordt beschermd |
| `unprotect` | Bescherming verwijderd | Een tag wordt vrijgegeven |
| `build` | Build | Een build is uitgevoerd |
| `mirrorRule` | Spiegel ingesteld | Een spiegelregel wordt ingesteld, gesynchroniseerd of gestopt |
| `mirror` | Tags gespiegeld | Een synchronisatie wijzigde tags in een doel |

## Meldingen

Het tabblad **Meldingen** van een repository geeft je een persoonlijke inbox met gebeurtenissen van die repository.

> **Let op:** Meldingen bestaan alleen in je browser. Arsenal verstuurt geen e-mail, chatbericht of webhook, en je keuzes gaan niet mee naar een andere browser of een ander apparaat.

1. Open de repository en kies **Meldingen**.
2. Vink onder **Meldingen in deze browser** de gebeurtenissen aan die je wilt volgen: `build`, `push`, `delete`, `mirror`, `restore`, `tag`, `pull` of `protect`.
3. Nieuwe passende gebeurtenissen verschijnen onder **Ongelezen**, met hun aantal.
4. Kies **Alles als gelezen markeren** om de lijst leeg te maken.

De lijst wordt elke 30 seconden vernieuwd zolang de pagina open is. Is de pagina dicht, dan wordt er niets verzameld. Kom je terug, dan zie je de gebeurtenissen sinds je laatste **Alles als gelezen markeren**, zolang ze bij de laatste 2.000 gebeurtenissen van de organisatie horen.

Blokkeert je browser lokale opslag, dan zie je "Voorkeuren konden niet worden bewaard." en gelden je keuzes alleen tot je de pagina verlaat.
