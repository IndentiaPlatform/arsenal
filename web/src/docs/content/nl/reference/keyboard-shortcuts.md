---
title: Sneltoetsen
description: De toetsen die in de Arsenal-webclient werken, op de IndentiaDB-runtime en op de legacy-backend.
order: 4
---

# Sneltoetsen

Arsenal heeft weinig eigen sneltoetsen. Het meeste werkt met de gewone browsertoetsen: `Tab` om tussen velden en knoppen te gaan, `Enter` om ze te activeren.

## IndentiaDB-runtime

| Toetsen | Waar | Wat het doet |
| --- | --- | --- |
| `Enter` | Elk formulier, zoals **Snel zoeken**, **Bestand zoeken** of **Bestandstaak** | Verstuurt het formulier. |
| `Escape` | Containerdialogen, zoals een repository aanmaken of een verwijdering bevestigen | Sluit de dialoog zonder op te slaan. Werkt niet zolang de wijziging wordt verstuurd. |
| `Ctrl` of `Cmd` + klik | Links in de zijbalk en in lijsten | Opent de pagina in een nieuw tabblad, zoals op elke website. |

Op de IndentiaDB-runtime is er geen sneltoets voor zoeken. Gebruik het veld **Snel zoeken** bovenaan de pagina.

## Legacy-backend

Deze sneltoetsen bestaan alleen in schermen die op de legacy-backend draaien.

| Toetsen | Waar | Wat het doet |
| --- | --- | --- |
| `Ctrl+K` of `Cmd+K` | Overal | Opent of sluit het zoekvenster. |
| `Ctrl+Enter` of `Cmd+Enter` | **AQL-query** (`/search/aql`) | Voert de query uit. |
| `Escape` | Zijpanelen en verschillende dialogen | Sluit het paneel of de dialoog. |
| `Enter` | Naamvelden die meerdere waarden verzamelen | Voegt de getypte naam toe als label. |
| `Pijl omhoog`, `Pijl omlaag`, `Home`, `End` | Leden van een virtuele repository | Verplaatst het geselecteerde lid omhoog, omlaag, naar boven of naar onder. |
