---
title: Scans, bewijs en governance op de legacy-backend
description: De schermen voor beveiligingsscans, bewijs en governance die alleen op de legacy-compatibiliteitsbackend bestaan.
order: 4
---

# Scans, bewijs en governance op de legacy-backend

De schermen op deze pagina bestaan alleen als de webapp met de legacy-compatibiliteitsbackend praat. Op de IndentiaDB-runtime tonen deze URL's "Niet beschikbaar op deze server". Ook op de legacy-backend werkt een scherm of knop alleen als de server de bijbehorende dienst aanbiedt; anders zie je "Niet beschikbaar op deze server".

> **Let op:** Deze schermen tonen wat de legacy-backend en de gekoppelde diensten melden. Een bevinding, een badge Geverifieerd of een geslaagde beoordeling is zo betrouwbaar als de dienst die hem leverde. De webapp voegt zelf geen controles toe.

## Beveiligingsscans

**Beveiligingsscans** op `/admin/scanning` is voor beheerders. Het scherm heeft deze tabbladen:

| Tabblad | Wat je er doet |
| --- | --- |
| Scans | **Scan starten** voor een artefact of repository op UUID. Open de **Bevindingen** van een scan en kies **Risico accepteren** met een reden en vervaldatum, of **Intrekken** voor een acceptatie. |
| Overtredingen | Beleidsovertredingen lezen, gefilterd op naam van de watch |
| Beleid | Beleid **Aanmaken**, **Bewerken** en verwijderen, met een begeleid formulier (minimale ernst, downloads blokkeren, de build laten falen) en **Verder in JSON** voor het volledige document |
| Bewaking | Watches **Aanmaken**, **Bewerken** en verwijderen; een watch koppelt beleid aan resources |
| Uitzonderingen | **CVE negeren** voor een project met reden en vervaldatum, of een uitzondering verwijderen |
| SBOM | **SBOM genereren** in CycloneDX of SPDX voor een artefact-UUID, en als JSON downloaden |
| Rapporten | **Nieuw rapport** over kwetsbaarheden, licenties, operationele risico's of overtredingen; een klaar rapport exporteren als CSV, JSON of PDF |
| Curatie | Vul een UUID van een stagingrepository in en kies dan **Goedkeuren** of **Blokkeren** voor klaargezette pakketten |

Elke rij heeft **Details** met de ruwe gegevens.

Om rekening mee te houden:

- Scans draaien in een scandienst van de legacy-backend. Zonder die dienst zijn er geen bevindingen.
- Alleen beveiligingsregels in beleid worden geëvalueerd. Licentieregels en regels voor operationele risico's worden opgeslagen, maar niet geëvalueerd.
- Containerimages worden niet gescand.

## Bewijs

Een tabblad **Bewijs** staat bij artefactdetails en pakketversies. Bij buildruns en versies van releasebundels verschijnt het alleen als de server de bijbehorende bewijsopvraag aanbiedt.

De lijst toont per record of het **Geverifieerd** is, het type en de leverancier, het onderwerp, en wanneer en door wie het is gemaakt. Met bekijken open je het predicaat, de specificatie en de handtekeninggegevens (sleutelalias, algoritme, fingerprint, tijdstip van ondertekenen, publieke sleutel). Met downloaden sla je het hele record op als JSON. Beheerders kunnen **Bewijs verwijderen**.

> **Waarschuwing:** De badge **Geverifieerd** toont de waarde `verified` die de server teruggeeft. De webapp controleert zelf geen handtekeningen. Een record zonder die waarde krijgt **Niet geverifieerd**.

## Governance

**AppTrust Governance** op `/governance` is voor beheerders. De pagina is alleen in het Engels. Ze heeft deze tabbladen:

- **Applications**: applicaties registreren, beoordelingen per applicatie bekijken en **Handmatig beoordelen**.
- **Policies**: governancebeleid maken met een maximum aantal kritieke CVE's, afdwingen of waarschuwen, en of een handtekening verplicht is.
- **Waivers**: een ontheffing aanvragen; beheerders keuren ontheffingen goed, wijzen ze af of trekken ze in.
- **Activity Log**: wijzigingen in governance.

Een handmatige beoordeling legt de feiten vast die je zelf invult: bundel, versie, fase, aantallen CVE's, of er een handtekening is, licenties en soorten bewijs. Arsenal controleert die feiten niet aan de hand van de artefacten. Laat ze onafhankelijk controleren voordat je op de uitkomst vertrouwt.

## Runtime

**Runtime Security** op `/runtime` toont geregistreerde clusters en hun workloads, en telt images die Arsenal kent tegenover onbekende images. Dit scherm heeft runtimecollectors nodig die aan de legacy-backend rapporteren.

Voor de functies van de IndentiaDB-runtime, zie [Toeleveringsketen](/docs/supply-chain/index).
