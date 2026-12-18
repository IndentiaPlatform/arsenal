---
title: Pakketten, artefacten en versies
description: Het verschil tussen een opgeslagen bestand, een pakket en een pakketversie, en hoe Arsenal het een uit het ander afleidt.
order: 4
---

# Pakketten, artefacten en versies

Arsenal toont dezelfde inhoud op twee manieren: als bestanden in repository's, en als pakketten met versies.

## Artefacten

Een **artefact** is één opgeslagen bestand op een pad in een repository, bijvoorbeeld `libs-release-local/com/acme/app/1.4.0/app-1.4.0.jar`. Elk artefact heeft:

- een **pad** en een **naam**;
- een **grootte**, een aanmaak- en wijzigingstijd, en wie het heeft gemaakt en gewijzigd;
- **checksums**: SHA-1, MD5 en SHA-256 op de compatibiliteitsbackend, SHA-256 op de native backend;
- **eigenschappen**: sleutel-waardeparen die jij of de server zet (zie [Eigenschappen](/docs/artifacts/properties));
- downloadstatistieken op de compatibiliteitsbackend.

Mappen zijn onderdeel van het pad. Ze kunnen ook eigenschappen hebben, maar het zijn geen artefacten. Je werkt met artefacten in [Artefacten](/artifacts); zie [Repository's doorbladeren](/docs/artifacts/browsing).

## Pakketten

Een **pakket** is een benoemde eenheid van een pakketformaat, zoals het npm-pakket `left-pad` of het Maven-artefact `com.acme:app`. Eén pakket kan bestanden hebben in meerdere repository's.

De pagina [Pakketten](/packages) stelt pakketten samen uit de opgeslagen bestanden. Voor elk bestand leest hij de naam en versie uit de eigenschappen van het formaat als de server die heeft vastgelegd, en anders uit het pad van het bestand:

| Formaat | Waar naam en versie vandaan komen |
|---|---|
| Maven, Gradle | De mappen: `group/path/artifact/version/`, getoond als `group:artifact`. |
| npm | De pakketmap en de naam van het `.tgz`-bestand. |
| PyPI | De bestandsnaam of de vastgelegde PyPI-metadata. |
| Docker / OCI | De imagemap en de tag; elke tag is een versie. |
| Debian, CRAN | Het deel `name_version` van de bestandsnaam. |
| Helm | De bestandsnaam van de chart, `name-version.tgz`. |

Checksumbestanden, `maven-metadata.xml`, indexen en losse bestanden horen bij geen enkel pakket. Virtuele repository's worden overgeslagen, zodat niets dubbel telt.

## Versies

Een **versie** is de verzameling bestanden van één pakket met één versienummer. De pagina van een versie toont een samenvatting, de leesmij als die er is, de bestanden, de repository's waar ze staan en de buildruns die ze hebben gepubliceerd.

Sommige versies hebben een label:

| Label | Betekenis |
|---|---|
| **Nieuwste** | De nieuwste versie van het pakket. |
| **Integratie** | Een Maven-snapshotversie. |
| **Skill** | De versie bevat een `SKILL.md`; het metadatablok daarvan staat op de versiepagina. |

## Op de native backend

De native backend heeft geen pakketweergave. Je werkt met losse bestanden, herkenbaar aan repository, pad en SHA-256. Modellen zijn de uitzondering: de modelhub groepeert modelbestanden tot modelversies; zie [Modellen](/docs/models/index).
