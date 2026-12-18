---
title: Onderhoud en opruimen
description: Bestanden verwijderen, integriteit controleren en opslag beheersen op de IndentiaDB-runtime, plus de onderhoudsschermen van de legacy-backend.
order: 8
---

# Onderhoud en opruimen

## Op de IndentiaDB-runtime

De native runtime heeft geen schermen voor onderhoud, opruimbeleid, back-ups of import/export. Dit is wat er wel is.

### Een bestand verwijderen

Op **Artefacten** zien gebruikers met het recht `delete` de knop **Verwijderen** bij een bestand. Na bevestiging stuurt de client de huidige SHA-256 van het bestand mee, zodat je alleen precies de versie verwijdert die je zag. De server markeert het pad dan als verwijderd (een tombstone). Het pad verdwijnt uit zoekresultaten en downloads, en een geïmporteerde catalogusregel voor hetzelfde pad kan niet terugkomen.

> **Let op:** Een bestand verwijderen maakt geen schijfruimte vrij. Bestanden worden per SHA-256-digest één keer per tenant opgeslagen en de bytes blijven in de blobmap staan. Er is geen garbage collection.

### Integriteit controleren

Zet vanuit [Taken](/docs/administration/jobs) een `integrity`-taak in de wachtrij om te controleren of een opgeslagen bestand nog klopt met grootte en SHA-256. Ook downloads controleren de digest voordat er een byte wordt verstuurd; bij een afwijking krijg je `422` in plaats van beschadigde data.

### Een bestand vrijgeven of afkeuren

Nieuwe uploads starten als `unscanned` en zijn niet te downloaden. Na een onafhankelijke scan en beleidstoets legt een beheerder het besluit vast met de CLI:

```sh
bws run -- node registry/cli.mjs decision released libs example/demo.bin "$digest"
bws run -- node registry/cli.mjs decision rejected libs example/demo.bin "$digest"
```

Dit legt een besluit vast; het start geen scanner.

### Containerrepositories

Retentie op een containerrepository verwijdert oude tags. Blobs waar geen tag meer naar verwijst, blijven op schijf staan en tellen mee voor het quotum van de organisatie. Zie [Containers](/docs/containers/index).

### Back-ups

Maak tegelijk een back-up van de tenantgrafen in IndentiaDB en van de blobmap. Zie [Opslag en back-up](/docs/operations/storage-and-backup).

## Op de legacy-compatibiliteitsbackend

De legacy-backend heeft deze schermen onder **Beheer**, groep **Systeem**:

| Scherm | Route | Wat het doet |
| --- | --- | --- |
| **Onderhoud** | `/admin/maintenance` | Schema's voor garbage collection en het opschonen van caches, een **Opslagquotum** met limiet en waarschuwingsniveau, en opslagwerk dat je nu kunt starten, zoals het opruimen van onbekende bestanden en het optimaliseren van de opslag. |
| **Opruimbeleid** | `/admin/cleanup` | Oude pakketten, builds en release bundles volgens schema opruimen. Een beleid uitproberen met een proefrun, direct uitvoeren, nalezen wat elke run verwijderde, alle lopende runs stoppen of al het beleid uitschakelen. |
| **Back-ups** | `/admin/backups` | Geplande back-ups van het hele systeem naar een map op de server. Alleen zichtbaar als de server systeemexport ondersteunt. |
| **Import & export** | `/admin/import-export/repositories` | Inhoud van een repository naar of uit een map op de server kopiëren. |
| **Systeemimport & -export** | `/admin/import-export/system` | Het hele systeem naar een map op de server exporteren, of een volledige export importeren. Alleen zichtbaar als de server dit ondersteunt. |

Paden op deze schermen zijn mappen op de server, niet op je eigen computer. **Nu uitvoeren** bij een opruimbeleid verwijdert alles wat het beleid vindt; doe eerst een proefrun.
