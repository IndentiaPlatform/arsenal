---
title: Repositories
description: Lokale, remote, virtuele en gefedereerde repository's, repositorysleutels, pakkettypen en de prullenbak.
order: 3
---

# Repositories

Een repository is een benoemde bak voor bestanden van één pakkettype, zoals Maven, npm of Docker. Clients wijzen naar een repository; de webapp toont hem als mappenstructuur.

## Repositorysleutels

Elke repository heeft een **sleutel**, zoals `libs-release-local`. De sleutel staat in URL's en clientconfiguratie en mag geen spaties bevatten. Op de compatibiliteitsbackend is een sleutel hoogstens 64 tekens lang en bestaat hij uit letters, cijfers, `.`, `_` en `-`. De sleutel van een remote repository mag niet op `-cache` eindigen.

## Repositoryklassen

Op de compatibiliteitsbackend heeft elke repository een klasse. Op de pagina [Artefacten](/artifacts) kun je erop filteren met **Klasse**.

| Klasse | Wat hij doet | Kun je ernaar uploaden? |
|---|---|---|
| **Lokaal** | Bewaart wat je uploadt. | Ja, met deployrecht. |
| **Remote** | Een cachende proxy voor een externe registry, zoals Maven Central of de npm-registry. Bestanden worden bij de eerste aanvraag bij de upstream opgehaald en in een cache bewaard. | Nee. |
| **Virtueel** | Zet meerdere repository's van hetzelfde pakkettype achter één adres. Downloads zoeken de leden op volgorde af. | Alleen via de **Standaard deployrepository**, als die is ingesteld. |
| **Gefedereerd** | Een lokale repository waarvan de inhoud gelijk wordt gehouden met leden op andere Arsenal-servers. | Ja, net als een lokale repository. |

### Remote repository's en hun cache

De browser toont wat de upstream aanbiedt naast wat al in de cache staat. Items die nog niet in de cache staan, krijgen **(niet in cache)**; het detailvenster zegt *Nog niet in de cache. De eerste download haalt het op bij de upstream.* Bestanden in de cache kun je eruit kopiëren of eruit verwijderen, maar naar een remote repository zelf kun je nooit uploaden.

### Virtuele repository's

Een virtuele repository bevat repository's van zijn eigen pakkettype; een virtuele repository van het type **Generic** kan elk type bevatten. Hij mag andere virtuele repository's bevatten, zolang daar geen kringloop uit ontstaat. Eigenschappen van items die je via een virtuele repository ziet, zijn alleen-lezen; wijzig ze in de repository waar het item echt staat.

## Pakkettypen

Het pakkettype bepaalt hoe clients met de repository praten en hoe Arsenal de bestanden leest. De webapp kan repository's maken van deze typen:

Maven, Gradle, npm, PyPI, Docker / OCI, Helm, Go, Cargo, NuGet, Terraform, Debian, RPM, Conda, CRAN, RubyGems, Conan, Ansible, Chef en Generic.

De compatibiliteitsbackend ondersteunt meer formaten dan de webapp kan maken; die repository's maakt een beheerder via de API. Zie [Pakketformaten en clients](/docs/artifacts/package-formats).

## De prullenbak

Staat de prullenbak aan, dan worden items die uit lokale repository's zijn verwijderd bewaard in een aparte bron, **Prullenbak**, onderaan de lijst met repository's. Daar kun je ze terugzetten of definitief verwijderen. Beheerders kunnen hem legen als de server dat ondersteunt. Staat de prullenbak uit, dan zegt de browser *De prullenbak staat op deze server niet aan.*

## Repository's op de native backend

De native backend kent geen repositoryklassen. Een repository is een sleutel waaronder bestanden worden opgeslagen en waar toegangsrechten naar verwijzen, zoals `libs` of `models`. Je operator geeft elk account per repositorysleutel de rechten `read`, `write` en `delete`. Er zijn geen remote of virtuele repository's en er is geen prullenbak.

## Wie repository's maakt

Beheerders maken en wijzigen repository's onder [Repositories](/admin/repositories). Zie [Beheer](/docs/administration/index).
