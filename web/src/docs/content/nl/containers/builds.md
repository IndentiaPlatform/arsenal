---
title: Builds
description: Wat een scratch-build doet, hoe je er een start en hoe je het buildlog leest.
order: 7
---

# Builds

Op het volledige platform staan Dockerfile-builds met Buildah en Git-triggers onder [Builds](/builds). Zie [Docker en OCI op het volledige platform](/docs/containers/full-registry) voor de vereisten. Hieronder lees je hoe een scratch-build in de zelfstandige native runtime werkt.

Een build in Arsenal verpakt **één gecontroleerd bestand** uit een generieke bestandsrepository als nieuw OCI-image en geeft het een tag. Hij is bedoeld om één binary of databestand als pullbaar image uit te leveren.

> **Waarschuwing:** Een build is geen Dockerfile-build. Er draait geen Dockerfile, shell of gebruikerscommando, er is geen basisimage en geen buildtrigger start een build. Zie [Wat een build niet is](#wat-een-build-niet-is).

## Wat een build oplevert

Van het bronbestand maakt Arsenal een image met:

- één laag, met het bestand op `/app/<bestandsnaam>` en een vaste tijdstempel,
- bestandsrechten `0755` als je de optie voor uitvoerbaar kiest, anders `0644`,
- een entrypoint `/app/<bestandsnaam>` als je de optie voor uitvoerbaar kiest,
- platform `linux/amd64` of `linux/arm64`, naar keuze,
- de labels `org.opencontainers.image.title` (`app/<bestandsnaam>`) en `io.arsenal.source.sha256` (de SHA-256 van het bronbestand).

Het resultaat is deterministisch: hetzelfde bestand met hetzelfde platform en dezelfde keuze voor uitvoerbaar geeft altijd dezelfde digest.

Omdat het image alleen dat ene bestand bevat, draait het als container alleen als het bestand een statisch uitvoerbaar programma voor het gekozen platform is.

## Voorwaarden

- Je bent systeembeheerder.
- De doelrepository is niet alleen-lezen, gearchiveerd of een spiegeldoel.
- Het bronbestand staat in een generieke bestandsrepository in Arsenal, is hooguit 32 MiB en is vrijgegeven of anderszins goedgekeurd voor download. Bestanden die na het uploaden nog worden vastgehouden, worden geweigerd. Hoe bestanden worden vrijgegeven, lees je in [Artefacten](/docs/artifacts/index).
- De doeltag is niet beschermd.

## Een build starten

1. Open de repository en kies het tabblad **Builds**.
2. Kies **Nieuwe build**.
3. Vul in:
   - **Bronrepository**: de generieke bestandsrepository met het bestand, bijvoorbeeld `inventory`,
   - **Bestandspad**: het pad van het bestand in die repository, bijvoorbeeld `tools/agent`,
   - **Tag**: de tag die je wilt aanmaken of verplaatsen,
   - **Platform**: `linux/amd64` of `linux/arm64`,
   - **Gebruik als uitvoerbaar startbestand**: aanvinken voor een programma, uit laten voor data.
4. Kies **Build starten**.

De build draait meteen. Is hij voltooid, dan wijst de tag naar het nieuwe image, dat je kunt pullen zoals elk ander. Bestond de tag al, dan verhuist hij en blijft de vorige digest in de [taghistorie](/docs/containers/tag-history).

## Builds volgen en herhalen

Het tabblad **Builds** van een repository toont de builds van die repository. [Builds](/container-builds) in de zijbalk toont builds van alle repositories die je kunt zien. Met **Builds zoeken** zoek je op repository, tag, account, pad, status, digest of build-ID.

Elke build toont **Voltooid** of **Mislukt**, de verwijzing, de verkorte uitvoerdigest, de starttijd en het account. Klap hem open voor het platform, de duur, het build-ID en het log. Het log is altijd in het Engels. Een voltooide build ziet er zo uit:

```text
Source inventory/tools/agent
Verified sha256:<source-sha256>
COPY /app/agent · 10752 bytes
Published v1 · sha256:<image-digest>
```

Kies **Opnieuw bouwen** bij een build om het formulier met dezelfde waarden te openen, pas aan wat nodig is en start hem opnieuw.

## Mislukte builds

Een build mislukt, en wordt vastgelegd als **Mislukt** met een logregel die zegt waarom, als:

- het bronbestand niet bestaat of niet is vrijgegeven: "Only released or clean source files can be packaged.",
- het bronbestand groter is dan 32 MiB: "Source exceeds the 32 MiB build limit."

Ongeldige invoer, zoals een fout pad, een onbekend platform of een beschermde tag, wordt geweigerd voordat de build start en laat geen buildregistratie achter.

## Wat een build niet is

| Niet beschikbaar | Wat je in plaats daarvan doet |
| --- | --- |
| Dockerfile- of Containerfile-builds | Bouw met podman, docker of buildah in je CI en push het resultaat |
| Buildtriggers vanuit een VCS-provider, webhook of CI-systeem | Start builds in de webapp, of push images vanuit CI |
| Commando's of scripts tijdens een build | Bereid het bestand voor voordat je het uploadt |
| Basisimages of meerdere bestanden | Bouw het image elders en push het |

De pagina **Builds** toont deze punten ook onder **Niet beschikbaar in deze runtime**.
