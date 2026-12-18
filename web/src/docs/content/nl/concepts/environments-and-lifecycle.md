---
title: Omgevingen en levenscyclus
description: Omgevingen, fasen en de levenscyclus waarlangs versies van release bundles worden gepromoveerd.
order: 6
---

# Omgevingen en levenscyclus

Deze begrippen bestaan alleen op de compatibiliteitsbackend.

## Omgevingen

Een **omgeving** benoemt een plek waar je software draait of een stap waar hij doorheen gaat, zoals `DEV`, `QA` of `PROD`. Rollen geven hun acties per omgeving, zodat een lid in `DEV` meer mag dan in `PROD`.

- **Globale omgevingen** kan elk project gebruiken.
- **Projectomgevingen** horen bij één project.

De naam van een omgeving begint met een letter, bevat letters, cijfers, `-` en `_`, en is hoogstens 32 tekens lang. Namen zijn uniek, ongeacht hoofdletters. Beheerders beheren ze onder [Omgevingen](/admin/environments).

## Fasen

Een **fase** is een stap in het releaseproces waaraan een set repository's is toegewezen. Er zijn twee soorten:

- **Promotiefasen** kunnen deel uitmaken van een levenscyclus.
- **Codefasen** niet.

Fasen zijn globaal of horen bij een project.

## De levenscyclus

De **levenscyclus** is de volgorde waarin versies van release bundles door de fasen worden gepromoveerd. Er is een globale levenscyclus en één per project. De releasefase, `PROD` tenzij je server een andere naam gebruikt, is altijd de laatste fase en kan niet worden verplaatst of losgekoppeld.

Een fase die in de levenscyclus zit, kun je niet verwijderen; koppel hem eerst los. Beheerders bewerken fasen en de levenscyclus onder [Fasen & levenscyclus](/admin/lifecycle).

## Hoe dit samenhangt

1. Een build publiceert bestanden naar repository's.
2. De bestanden worden verzameld in een versie van een release bundle.
3. Die versie wordt langs de levenscyclus van fase naar fase gepromoveerd, tot aan de releasefase.
4. Rollen en omgevingen bepalen wie bij elke stap mag handelen.
5. Opruimbeleid kan versies bewaren die bepaalde omgevingen hebben bereikt; zie [Opruimbeleid](/docs/artifacts/cleanup-policies).

Release bundles en promotie worden beschreven in [Toeleveringsketen](/docs/supply-chain/index).
