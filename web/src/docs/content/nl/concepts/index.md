---
title: Concepten
description: De ideeën achter Arsenal, van repositories en pakketten tot projecten, rechten en opslag.
order: 0
---

# Concepten

Deze pagina's leggen de begrippen uit die je in Arsenal tegenkomt en hoe ze samenhangen. Ze beschrijven gedrag, geen configuratie; voor instelstappen zie [Beheer](/docs/administration/index).

| Pagina | Waar het over gaat |
|---|---|
| [Backends en opslag](/docs/concepts/backends-and-storage) | De native IndentiaDB-backend en de compatibiliteitsbackend, en waar je gegevens terechtkomen. |
| [Tenants en projecten](/docs/concepts/tenants-and-projects) | Hoe een installatie is ingedeeld en wat het projectbereik doet. |
| [Repositories](/docs/concepts/repositories) | Lokale, remote, virtuele en gefedereerde repository's, en de prullenbak. |
| [Pakketten, artefacten en versies](/docs/concepts/packages-and-artifacts) | Bestanden tegenover pakketten tegenover versies. |
| [Rechten](/docs/concepts/permissions) | Wie wat mag lezen, uploaden, verwijderen en beheren. |
| [Omgevingen en levenscyclus](/docs/concepts/environments-and-lifecycle) | Omgevingen, fasen en de volgorde waarin releases doorschuiven. |

## In het kort

- Een **repository** bevat bestanden. Sommige bewaren wat je uploadt, sommige cachen een externe registry, sommige combineren andere repository's.
- Elk opgeslagen bestand is een **artefact**, met een pad, checksums en eigenschappen.
- Arsenal groepeert de bestanden van een pakketformaat tot **pakketten** en hun **versies**.
- **Rechten** bepalen wie elke repository mag lezen, ernaar mag uploaden, eruit mag verwijderen of hem mag beheren.
- Op de compatibiliteitsbackend bundelen **projecten** repository's, leden en opslag; **omgevingen** en **fasen** beschrijven waar releases heen gaan.
- Op de native backend bedient een installatie één **tenant**; toegang wordt per repository voor elk account ingesteld.

Zie de [Woordenlijst](/docs/reference/glossary) voor korte definities.
