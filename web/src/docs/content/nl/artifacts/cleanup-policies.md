---
title: Opruimbeleid
description: Oude pakketten, builds en release bundles volgens een schema verwijderen, een beleid uitproberen met een proefrun en lezen wat elke run heeft verwijderd.
order: 9
---

# Opruimbeleid

**Opruimbeleid** (`/admin/cleanup`, onder **Beheer**) verwijdert oude inhoud volgens een schema. Er zijn drie soorten:

| Soort | Verwijdert |
|---|---|
| **Pakketten** | Pakketversies in repository's. |
| **Builds** | Build-informatie, en desgewenst de artefacten van de build. |
| **Release bundles** | Versies van release bundles. |

Opruimbeleid bestaat alleen op de compatibiliteitsbackend. De native backend heeft geen opruimscherm.

> **Let op:** Een beleid dat draait, verwijdert echt. Probeer het altijd eerst uit met **Proefrun**.

## Een beleid maken

Kies **Beleid maken** en kies de soort. De editor heeft vier stappen.

### Naam en project

- **Sleutel**: letters, cijfers, `-` en `_`, beginnend met een letter of cijfer, hoogstens 40 tekens. De sleutel kan later niet meer veranderen.
- **Beschrijving**: optioneel.
- **Project**: een projectbeleid raakt alleen de items van dat project. Zonder project is het beleid globaal.
- **Alle projecten meenemen**: standaard laat een globaal beleid items van projecten met rust. Zet dit aan om ze mee te nemen.

### Waar het naar kijkt

Voeg namen of patronen toe, zoals `libs-*` of `**`, en druk na elk op Enter.

- **Repositories**, **Builds** of **Release bundles**: wat het beleid meeneemt. Voeg er minstens één toe.
- **Repositories overslaan**, **Builds overslaan** of **Release bundles overslaan**: uitzonderingen.
- Bij pakketten ook **Pakkettypen** (vink er minstens één aan), **Pakketten** en **Pakketten overslaan**.

### Voorwaarden

Een item wordt verwijderd als het aan elke ingestelde voorwaarde voldoet. Stel minstens één leeftijd in, anders weigert de editor het beleid.

| Voorwaarde | Soorten | Betekenis |
|---|---|---|
| **Meer dan … maanden geleden gemaakt** | Alle | Hele maanden. |
| **… maanden niet gedownload** | Pakketten | Hele maanden. |
| **Altijd de laatste … versies bewaren** | Pakketten, release bundles | De nieuwste versies blijven staan, hoe oud ze ook zijn. |
| **Altijd de laatste … builds bewaren** | Builds | De nieuwste builds blijven staan. |
| **Ook de artefacten van de build verwijderen** | Builds | Anders wordt alleen de build-informatie verwijderd. |
| **Versies bewaren die gepromoveerd zijn naar** | Release bundles | Omgevingen; een versie die naar een daarvan gepromoveerd is, wordt nooit verwijderd. |

Laat een maandveld leeg om die voorwaarde niet te gebruiken. Laat het bewaarveld leeg om er bewust geen te bewaren.

### Schema

- **Schema (cron)**: wanneer het beleid draait zolang het is ingeschakeld. Standaard is dat `0 0 3 ? * SUN`, zondag om 03:00.
- **Ingeschakeld**: een uitgeschakeld beleid draait alleen als je het zelf start.
- **Hoogstens items per run** en **Langste run (minuten)**: optionele grenzen.
- **Prullenbak overslaan** (pakketten): verwijderde pakketten zijn meteen weg in plaats van in de prullenbak bewaard.

Kies **Beleid maken** om op te slaan.

## Beleid beheren

Het tabblad **Beleid** toont elk beleid met de soort, het project, wat het verwijdert, het schema en een schakelaar **Ingeschakeld**. Filter op naam of beschrijving, of op soort.

Per beleid:

- **Proefrun** start een run die niets verwijdert. Het tabblad **Runs** toont wat er verwijderd zou worden.
- **Nu uitvoeren** verwijdert alles wat het beleid vindt, nadat je hebt bevestigd.
- **Bewerken** opent de editor. De sleutel blijft hetzelfde.
- **Verwijderen** haalt het beleid en zijn schema weg. Eerdere runs blijven in de geschiedenis.

Voor al het beleid tegelijk:

- **Alle runs stoppen** stopt elke lopende opruimrun. Wat al is verwijderd, blijft verwijderd.
- **Alle beleid uitschakelen** stopt geplande runs tot je beleid weer inschakelt. Lopende runs worden niet gestopt.

## De runs lezen

Het tabblad **Runs** toont geplande en handmatige runs met de modus, de status (**Bezig**, **Voltooid**, **Mislukt**, **Gestopt** of **Onbekend**), begin- en eindtijd, aantal items en grootte.

- **Samenvatting** toont wat een run heeft verwijderd, of bij een proefrun wat hij zou verwijderen.
- **Rapport** downloadt het volledige rapport van een run.

Het opruimen van containerrepository's werkt anders; zie [Containers](/docs/containers/index).
