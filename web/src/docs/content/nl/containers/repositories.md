---
title: Repositories
description: Een repository aanmaken, zichtbaarheid, toegang, retentie en alleen-lezen instellen, en een repository archiveren of herstellen.
order: 2
---

# Repositories

Een repository bevat de images en tags van één imagenaam, zoals `studio/api`. Arsenal maakt een repository niet aan bij de eerste push: maak de repository in de webapp aan voordat een client ernaar pusht.

## Een repository aanmaken

Je moet eigenaar van de organisatie zijn.

1. Open [Containerrepositories](/containers) of het tabblad **Repositories** van een organisatie.
2. Kies **Nieuwe repository**.
3. Kies de **Organisatie**, vul de **Repositorynaam** in en eventueel een **Beschrijving**.
4. Vink **Intern leesbaar voor alle ingelogde accounts** aan als iedereen die kan inloggen eruit mag pullen. Laat het uit voor een privérepository.
5. Kies **Opslaan**. De repositorypagina gaat open.

Voor repositorynamen gelden dezelfde regels als voor organisatienamen: kleine letters, cijfers, `.`, `_` en `-`, beginnen en eindigen met een letter of cijfer, hooguit 100 tekens.

## Repositories zoeken

[Containerrepositories](/containers) toont alle repositories die je kunt zien, over organisaties heen. Zoek met het zoekveld (**Repositories zoeken**) op naam of beschrijving, en gebruik de lijst **Filter**:

| Filter | Toont |
| --- | --- |
| Alle actieve | Alle repositories die niet gearchiveerd zijn |
| Favorieten | Repositories die je met de ster hebt gemarkeerd |
| Privé | Repositories die niet intern zijn |
| Intern | Repositories die elk ingelogd account kan lezen |
| Archief | Gearchiveerde repositories (alleen zichtbaar voor beheerders van de repository) |

Elke rij toont de zichtbaarheid, het aantal geldige tags, de opslag, een activiteitsbalk over 14 dagen en het tijdstip van de laatste actie.

Onder de lijst staat een activiteitsgrafiek van alle repositories die je kunt zien. Zie [Activiteit, gebruikslog en meldingen](/docs/containers/activity-and-logs).

### Favorieten

Kies de ster vóór een repository om hem als favoriet te markeren. Favorieten worden per account in je browser bewaard. In een andere browser of op een ander apparaat zie je ze niet.

## Het repositoryoverzicht

Het tabblad **Activiteit** is de startpagina van een repository. Je ziet het aantal geldige tags en images, de gebruikte opslag, de activiteitsgrafiek en een blok **Client instellen** met opdrachten die je kunt kopiëren:

```sh
podman login <registry-host>
podman pull <registry-host>/<org>/<repo>:<tag>
podman push <image> <registry-host>/<org>/<repo>:<tag>
```

De pushopdracht staat er alleen als je naar de repository mag schrijven. Voor docker en skopeo, zie [Client instellen](/docs/containers/client-setup).

## Toegang regelen

Beheerders van de repository regelen de toegang op het tabblad **Toegang**.

- **Account toevoegen** geeft één account een rol op deze repository.
- **Team koppelen** geeft een team van deze organisatie een rol op deze repository. De knop verschijnt zodra de organisatie een team heeft.
- Met **Wijzigen** pas je een rol aan, met **Intrekken** haal je hem weg.

De rollen zijn **Lezen**, **Schrijven** en **Beheer**. De lijst toont alleen directe rechten op deze repository. Organisatierollen en interne zichtbaarheid tellen ook mee; de hoogste rol wint. Zie [Hoe rollen samenwerken](/docs/containers/organizations#hoe-rollen-samenwerken).

## Repository-instellingen

Beheerders van de repository wijzigen op **Instellingen**:

| Instelling | Effect |
| --- | --- |
| **Beschrijving** | Staat in lijsten en op de repositorypagina |
| **Intern leesbaar voor alle ingelogde accounts** | Elk ingelogd account kan de repository lezen. Uit betekent privé. |
| **Alleen-lezen. Blokkeer pushes en tagwijzigingen.** | Blokkeert pushes, tagwijzigingen, builds, terugzetten en kopiëren naar de repository. Pullen blijft werken. Op een spiegeldoel pauzeert dit de spiegel. |
| **Aantal recente tags bewaren** | Retentie, zie hieronder |

Kies **Opslaan** om de wijziging door te voeren. De badges naast de repositorynaam tonen **Privé** of **Intern**, en zo nodig **Alleen-lezen** of **Gearchiveerd**.

### Retentie: aantal recente tags bewaren

**Aantal recente tags bewaren** bepaalt hoeveel tags de repository houdt, van 0 tot 10000. Met `0` staat opschonen uit; dat is de standaard.

Staat de waarde boven 0, dan schoont Arsenal op bij de volgende tagtoewijzing: een push met tag, een nieuwe of verplaatste tag, terugzetten, kopiëren of een spiegelsynchronisatie. Arsenal verwijdert dan de oudste tags boven de grens, gerekend vanaf de laatste wijziging. Beschermde en verlopen tags tellen niet mee en worden nooit opgeschoond. Alleen de instelling wijzigen verwijdert nog niets.

Opgeschoonde tags staan in de [taghistorie](/docs/containers/tag-history) met de actie **Opgeschoond** en zijn daar terug te zetten. De images blijven in de repository en zijn op digest te pullen. Opschonen maakt geen opslag vrij; zie [Opslag en quota](/docs/containers/storage-and-quotas).

## Archiveren en herstellen

Met archiveren haal je een repository uit gebruik zonder iets kwijt te raken.

1. Open **Instellingen** van de repository.
2. Kies **Archiveren** en bevestig.

Een gearchiveerde repository blokkeert pulls en pushes. Hij verdwijnt uit beeld voor iedereen behalve beheerders van de repository, en de inhoud telt nog mee voor het quotum van de organisatie.

Terughalen doe je via het filter **Archief** op [Containerrepositories](/containers), of door de repository te openen, en dan **Herstellen** te kiezen.

## Een repository verwijderen

Een repository verwijderen kan niet; archiveer hem in plaats daarvan. Losse tags kun je wel verwijderen; images en hun lagen blijven bewaard. Zie [Niet beschikbaar](/docs/containers/not-available).
