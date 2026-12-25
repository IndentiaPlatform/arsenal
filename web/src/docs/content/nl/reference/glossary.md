---
title: Begrippenlijst
description: De belangrijkste Arsenal-begrippen in het Nederlands en Engels, elk met een korte uitleg.
order: 2
---

# Begrippenlijst

De begrippen staan in het Nederlands, met het Engelse woord dat je in de code, API en Engelse documentatie tegenkomt.

## Accounts en toegang

| Begrip | Engels | Betekenis |
| --- | --- | --- |
| Account | Account | Een identiteit met een naam binnen één tenant. Mensen en automatisering gebruiken allebei accounts. |
| Accountsleutel | Account key | Het geheim van een account. Je gebruikt het als wachtwoord, bearer-sleutel of OCI-wachtwoord. Arsenal bewaart alleen een controlewaarde. |
| Beheerder | Administrator | Een account met toegang tot elke repository en tot de beheerschermen. |
| Dezelfde origin | Same origin | Een verzoek van een pagina met hetzelfde schema, dezelfde host en dezelfde poort. Arsenal weigert wijzigingen van andere origins. |
| Issuer | Issuer | De OpenID Connect-identiteitsprovider waarmee mensen inloggen. |
| Koppeling | Binding | De verbinding tussen een OIDC-subject en een Arsenal-account, ingesteld in `ARSENAL_OIDC_BINDINGS`. |
| PKCE | PKCE | Proof Key for Code Exchange. Arsenal gebruikt het altijd, met S256, bij single sign-on. |
| Recht | Grant | Toestemming op één repository: `read`, `write` of `delete`. |
| Redirect-URI | Redirect URI | Het adres waar de issuer de browser na het inloggen naar terugstuurt. |
| Sessie | Session | Een aanmelding in de browser, bewaard in een cookie voor 15 minuten en verlengd tot hoogstens 8 uur. |
| Subject | Subject | De vaste ID die de issuer aan een persoon geeft (`sub`). |
| Tenant | Tenant | Een afgeschermde set gegevens in IndentiaDB, gekozen met `ARSENAL_TENANT`. |

## Bestanden en repositories

| Begrip | Engels | Betekenis |
| --- | --- | --- |
| Artefact | Artifact | Een opgeslagen bestand, pakket, image of model. |
| Blobmap | Blob directory | De map op schijf waarin Arsenal de inhoud van bestanden bewaart, op naam van de SHA-256. |
| Catalogusrevisie | Catalog revision | Een vaste, geïmporteerde lijst bestanden uit de legacy-backend, op naam van een hash. |
| Digest | Digest | Een hash van de inhoud, zoals `sha256:...`. Dezelfde inhoud heeft altijd dezelfde digest. |
| Intrekken | Revoke | Een vrijgave terugdraaien, zodat het item niet meer te downloaden is. |
| Quarantainestatus | Quarantine state | Of een bestand te downloaden is: `unscanned`, `clean`, `released`, `rejected` of `deleted`. |
| Repository | Repository | Een verzameling artefacten met een naam en eigen rechten. |
| SHA-256 | SHA-256 | De checksum waarmee Arsenal de inhoud van bestanden herkent en controleert. |
| Verwijdermarkering | Tombstone | Het record dat achterblijft als een bestand wordt verwijderd. Het voorkomt dat verwijderde bestanden terugkomen. |
| Vrijgeven | Release | Een bestand of modelsnapshot beschikbaar maken om te downloaden. |

## Containers

| Begrip | Engels | Betekenis |
| --- | --- | --- |
| Bewaarbeleid | Retention | Regels die oude tags opruimen. De lagen blijven opgeslagen. |
| Containerrepository | Container repository | Een repository voor OCI-images binnen een organisatie, met de naam `{org}/{repo}`. |
| Gebruikslog | Usage log | De lijst met push-, pull- en instellingsgebeurtenissen in een organisatie. |
| Manifest | Manifest | Het document dat een image beschrijft: lagen, configuratie en platform. |
| Mirror | Mirror | Een regel die tags kopieert tussen repositories binnen hetzelfde register. |
| OCI | OCI | Open Container Initiative, de standaard voor images en registers die Docker en Podman volgen. |
| Organisatie | Organization | Een groep containerrepositories met leden, teams en een quotum. |
| Quotum | Quota | De maximale opslag voor een organisatie. |
| Tag | Tag | Een naam zoals `1.4.2` of `latest` die naar een manifest wijst. |
| Team | Team | Een groep leden in een organisatie die toegang tot repositories krijgt. |

## Modellen

| Begrip | Engels | Betekenis |
| --- | --- | --- |
| Bewijs | Evidence | Een document bij een snapshot of image, zoals een scanresultaat of SBOM. |
| Modelbron | Model source | Een Hugging Face-compatibele server waaruit Arsenal modellen importeert. |
| Modelsnapshot | Model snapshot | Eén vaste revisie van een model met al zijn bestanden, gecontroleerd op hash. |

## Toeleveringsketen en taken

| Begrip | Engels | Betekenis |
| --- | --- | --- |
| Inventarisrevisie | Inventory revision | Een gepubliceerde, vaste inventaris van componenten waar de rapporten op draaien. |
| Lease | Lease | De twee minuten dat een worker een taak vasthoudt voordat een andere worker hem mag overnemen. |
| Rapport | Report | Een antwoord dat uit een inventarisrevisie wordt berekend, zoals licenties of leveranciers. |
| SBOM | SBOM | Software Bill of Materials: een lijst van de componenten in een stuk software. |
| Taak | Job | Werk op de achtergrond, zoals een integriteitscontrole of een rapport. |
| VEX | VEX | Vulnerability Exploitability eXchange: een verklaring of een bekende kwetsbaarheid een product raakt. |
| Worker | Worker | Het proces dat taken uit de wachtrij haalt en uitvoert. |

## Runtime en bedrijfsvoering

| Begrip | Engels | Betekenis |
| --- | --- | --- |
| IndentiaDB | IndentiaDB | De graafdatabase waarin alle Arsenal-records staan. |
| IndentiaDB-runtime | IndentiaDB runtime | De huidige Arsenal-server, die zijn gegevens in IndentiaDB opslaat. |
| Legacy-backend | Legacy compatibility backend | De oudere server op PostgreSQL. Verschillende schermen werken alleen daar. |
| Named graph | Named graph | Een afgescheiden deel van de gegevens in IndentiaDB. Elke tenant heeft eigen graphs. |
| Reverse proxy | Reverse proxy | De webserver vóór Arsenal die TLS afhandelt en verzoeken doorstuurt. |

Zie ook [Concepten](/docs/concepts/index).
