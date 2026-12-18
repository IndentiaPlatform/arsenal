---
title: Opslag en back-up
description: Waar de IndentiaDB-runtime zijn data bewaart, hoeveel ruimte hij nodig heeft en hoe je back-ups maakt en terugzet.
order: 6
---

# Opslag en back-up

## Waar data staat

| Data | Locatie | Toelichting |
| --- | --- | --- |
| Accounts, rechten, sessies, taken, metadata van bestanden en containers, besluiten, grafen van de toeleveringsketen, modelmanifesten | IndentiaDB, named graphs onder `https://id.indentia.ai/sources/{tenant}/arsenal/` | Elk record heeft een versie. |
| Bytes van bestanden en containerimages | `ARSENAL_BLOB_ROOT/{tenant}/{aa}/{sha256}` | Op inhoud geadresseerd: dezelfde bytes staan één keer per tenant op schijf. |
| Lopende containeruploads | `ARSENAL_BLOB_ROOT/{tenant}/oci-staging/` | Gaan naar de definitieve plek zodra de digest klopt. |
| Modelbestanden | De blobmap, of een SeaweedFS-bucket onder `tenants/{tenant}/models/sha256/...` | Zie [Modellen](/docs/models/index). |
| Lopende OIDC-aanmeldingen | Geheugen van het API-proces | Gaan verloren bij een herstart; gebruikers beginnen opnieuw. |

Houd `ARSENAL_BLOB_ROOT` afgeschermd voor iedereen behalve het serviceaccount dat Arsenal draait: maak de map vóór de eerste start zelf aan met modus `0700`. Een ontbrekende map maakt de API aan met standaardrechten.

## Ruimte

- Elke upload gaat eerst naar een tijdelijk bestand in de blobmap, en elke download kopieert het bestand eerst naar een tijdelijk bestand daar terwijl de digest wordt gecontroleerd. Reserveer vrije ruimte voor één extra kopie per gelijktijdige overdracht.
- Een bestand of containertag verwijderen maakt geen ruimte vrij. Gededupliceerde bytes blijven staan en er is geen garbage collection.
- Containerorganisaties kunnen een quotum hebben; uploads daarboven worden geweigerd.

## Back-up maken

Maak hiervan samen een back-up, op hetzelfde moment, zodat metadata en bytes bij elkaar passen:

1. de named graphs van de tenant in IndentiaDB (met de back-upmiddelen van IndentiaDB zelf);
2. de volledige map `ARSENAL_BLOB_ROOT`;
3. de SeaweedFS-bucket, als je die voor modellen gebruikt;
4. je configuratie: omgevingsvariabelen, koppelingen, modelbronnen en de geheimen in je secretmanager.

De eenvoudigste consistente aanpak: stop de API en de workers, maak de back-ups en start ze weer. Arsenal heeft op deze runtime geen ingebouwde back-uptaak.

> **Let op:** Een back-up van de database zonder de blobmap, of andersom, levert bestanden op waarvan de metadata naar ontbrekende bytes wijst. Een download van zo'n bestand mislukt dan met een integriteitsfout in plaats van verkeerde data terug te geven.

## Terugzetten

1. Stop de API en de workers.
2. Zet de IndentiaDB-grafen en de blobmap (en de bucket) terug uit dezelfde back-upset.
3. Start met dezelfde `ARSENAL_TENANT` en `ARSENAL_CATALOG` als voorheen.
4. Controleer `/readyz`, log in en download een bekend bestand.

Bewaar bij het terugzetten van een catalogus de verwijdermarkeringen (tombstones). Zonder die markeringen kunnen bestanden die na een import zijn verwijderd, terugkomen uit de geïmporteerde catalogus.

Browsersessies horen bij de back-up. Zet je een oudere stand terug, dan zijn sessies van na de back-up weg en loggen gebruikers opnieuw in.

## Legacy-compatibiliteitsbackend

De legacy-backend bewaart metadata in PostgreSQL en bytes in zijn eigen opslagbackends (bestandssysteem, S3, GCS, Azure). Hij heeft back-upschema's en systeemexport in de webclient (**Back-ups**, **Systeemimport & -export**). Die dekken de IndentiaDB-runtime niet.
