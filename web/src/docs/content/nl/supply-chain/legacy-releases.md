---
title: Builds, releasebundels en distributie op de legacy-backend
description: Schermen voor buildinfo, releasebundels, promotie, levenscyclusfasen en distributie die alleen op de legacy-compatibiliteitsbackend bestaan.
order: 5
---

# Builds, releasebundels en distributie op de legacy-backend

De schermen op deze pagina bestaan alleen als de webapp met de legacy-compatibiliteitsbackend praat. Op de IndentiaDB-runtime tonen deze URL's "Niet beschikbaar op deze server", en daar bestaan geen releasebundels, promotie of levenscyclusfasen. Ook op de legacy-backend verschijnen sommige acties alleen als de server de bijbehorende dienst aanbiedt.

Deze schermen zijn iets anders dan de container-[builds](/docs/containers/builds) op de IndentiaDB-runtime.

## Buildinfo

**Builds** op `/builds` toont de buildinformatie die CI-tools hebben geüpload: buildnaam, laatste run, starttijd, project, aantal runs en een eventuele releasebundel die ervan is gemaakt.

- Beheerders kunnen **Buildinfo uploaden**.
- Op een build op `/builds/<naam>` kan iedereen runs selecteren en **Releasebundel maken** kiezen. Beheerders kunnen de build verwijderen, **Hernoemen…** en oude runs opruimen.
- Een run op `/builds/<naam>/<nummer>` heeft de tabbladen **Gepubliceerde modules**, omgeving, **VCS**, **Issues**, **Build-info JSON**, **Verschil** en **Releasegeschiedenis**, en een tabblad **Bewijs** als de server dat aanbiedt. **Artefacten downloaden** slaat de artefacten van de run op als zip.

### Een buildrun promoten

Beheerders kunnen bij een run **Promoten…** kiezen. Je geeft een status, een opmerking, de doel- en bronrepository, of er gekopieerd wordt (anders verplaatst) en of artefacten en afhankelijkheden meegaan. Met een proefrun controleer je de promotie zonder iets te wijzigen.

Buildinfo is wat je CI heeft geüpload. Arsenal bouwt of reproduceert niets om dat te bevestigen.

## Releasebundels

**Releasebundels** op `/release-bundles` toont bundels die op deze server zijn gemaakt of van andere locaties zijn ontvangen, met hun versies.

### Een releasebundel maken

1. Kies **Releasebundel maken** en daarna **Uit builds**, **Uit releasebundels** of **Uit artefacten** (artefactpaden of een AQL-query).
2. Vul bij de details de naam en versie in, en eventueel een ondertekeningssleutel.
3. Kies de inhoud, controleer die en kies **Maken**.

### Versies en promotie

Een bundelpagina heeft de tabbladen **Versies** en **Fasebord**. Het fasebord heeft een kolom per levenscyclusfase en **Niet toegewezen** voor versies die nog niet zijn gepromoot. Slepen kan niet: kies een kaart en gebruik dan **Versie openen**, **Promoten…** of **Terugdraaien uit {stage}…**.

Een versiepagina op `/release-bundles/<naam>/<versie>` heeft de tabbladen **Tijdlijn**, **Inhoud**, **Inhoudsgraaf**, **Specificatie** en **Eigenschappen**, plus **Bewijs** als de server dat aanbiedt. Beheerders vinden onder **Acties** de opties **Promoten…**, **Terugdraaien uit {stage}…** en **Versie verwijderen…**.

**Promoten…** vraagt om de **Promotiefase**, kopiëren of verplaatsen, de **Doelrepositories** en of bestaande bestanden overschreven mogen worden. Na het versturen volgt het venster de promotie en toont het de uitkomst van elke poort.

Exporteren en importeren van archieven van releasebundels hangen af van een serverfunctie die hier niet wordt aangeboden; die knoppen blijven verborgen.

## Fasen en levenscyclus

**Fasen & levenscyclus** op `/admin/lifecycle` is voor beheerders.

- **Fasen**: globale fasen of fasen van het gekozen project aanmaken, bewerken en verwijderen. Met een project gekozen zijn globale fasen alleen-lezen.
- **Levenscyclus**: met **Levenscyclus bewerken** zet je fasen op volgorde, koppel je ze aan of los, en kies je **Opslaan**.
- De releasefase `PROD` is gereserveerd. Die is altijd de laatste fase van elke levenscyclus en kan niet worden bewerkt, verwijderd of verplaatst.

## Distributie

**Distribution & Edge Nodes** op `/distribution` is voor beheerders. De pagina is alleen in het Engels.

- **Edge Nodes**: een edge registreren, een gezondheidscontrole draaien of een node verwijderen.
- **Distribution Jobs**: een voorbeeld van de distributie van een releasebundel bekijken en per taak de doelen zien.
- **Dragonfly preheat**: een OCI-image voorverwarmen en de status vernieuwen.

> **Waarschuwing:** **Preview distribution** is altijd een proefrun: "Preview only. No artifacts are sent." Een voorbeeld brengt geen release naar een edge.

Voor de IndentiaDB-runtime, zie [Toeleveringsketen](/docs/supply-chain/index).
