---
title: Organisaties, teams en leden
description: Een organisatie aanmaken, leden en teams toevoegen, en begrijpen hoe rollen samenwerken.
order: 1
---

# Organisaties, teams en leden

Een organisatie is de namespace vóór elke repositorynaam. Er staan ook de mensen en teams in die toegang krijgen, en het opslagquotum voor alle repositories van de organisatie.

## Een organisatie aanmaken

Alleen een systeembeheerder kan een organisatie aanmaken.

1. Open [Organisaties](/organizations).
2. Kies **Nieuwe organisatie**.
3. Vul de **Organisatienaam** in en eventueel een **Beschrijving**.
4. Kies **Opslaan**. De pagina van de nieuwe organisatie gaat open.

Een organisatienaam bestaat uit kleine letters, cijfers, `.`, `_` en `-`, begint en eindigt met een letter of cijfer en is hooguit 100 tekens lang. De naam moet uniek zijn.

Een nieuwe organisatie heeft geen leden, geen teams en geen quotumgrens. Een organisatie hernoemen of verwijderen kan daarna niet meer.

## De organisatiepagina

De lijst met organisaties toont elke organisatie die je kunt zien, met beschrijving en aantal repositories. Eigenaren zien ook het aantal teams, de gebruikte opslag en het quotum.

Een organisatiepagina op `/organizations/<org>` heeft deze tabbladen:

| Tabblad | Wie het ziet | Inhoud |
| --- | --- | --- |
| Repositories | Iedereen met toegang | De repositories die je kunt zien, met **Nieuwe repository** voor eigenaren |
| Activiteit | Iedereen met toegang | Activiteitsgrafiek van de organisatie |
| Gebruikslog | Iedereen met toegang | Gebeurtenissenlog van de organisatie |
| Teams en leden | Eigenaren | Rollen van leden en teams |
| Instellingen | Eigenaren | Beschrijving en opslagquotum |

Leden die geen eigenaar zijn, zien alleen repositories en gebeurtenissen waarvoor ze minstens leesrechten hebben.

## Een account een rol in de organisatie geven

Een organisatierol geldt voor elke repository in die organisatie, ook voor repositories die je later aanmaakt.

1. Open de organisatie en kies **Teams en leden**.
2. Kies onder **Directe toegang** de knop **Account toevoegen**.
3. Vul het **Account** in en kies een **Rol**: **Lezen**, **Schrijven** of **Beheer**.
4. Kies **Opslaan**.

Het account moet al in Arsenal bestaan en actief zijn. Anders krijg je "Account, tag of image niet gevonden." Met **Wijzigen** pas je de rol aan, met **Intrekken** haal je hem weg.

Een account met de rol **Beheer** op de organisatie is **eigenaar**. Eigenaren mogen alles in de organisatie, ook teams, leden, quotum en spiegeling beheren.

## Teams

Een team is een groep accounts met een naam, binnen één organisatie. Een team op zich geeft nog geen rechten. Je geeft een team per repository een rol, op het tabblad **Toegang** van die repository.

Een team aanmaken en leden toevoegen:

1. Open **Teams en leden**.
2. Kies **Nieuw team**, vul de **Teamnaam** in en kies **Opslaan**. Voor teamnamen gelden dezelfde regels als voor organisatienamen.
3. Kies op de teamkaart **Lid toevoegen**, vul het **Account** in en kies **Opslaan**.

Met **Lid verwijderen** haal je iemand uit een team. **Team verwijderen** verwijdert het team en alle repositoryrechten die via dat team liepen.

Hoe je een team toegang tot een repository geeft, staat in [Repositories](/docs/containers/repositories#toegang-regelen).

## Hoe rollen samenwerken

Per repository neemt Arsenal de hoogste van:

- je organisatierol,
- **Lezen**, als de repository intern is,
- de rol van elk team waarin je zit en dat een recht op de repository heeft,
- je directe accountrecht op de repository.

Systeembeheerders en eigenaren van de organisatie hebben altijd **Beheer**.

| Rol | Mag |
| --- | --- |
| **Lezen** | Images pullen, tags, images, taghistorie, builds en logs bekijken, meldingen instellen |
| **Schrijven** | Alles van Lezen, plus pushen, tags maken en verplaatsen, een vervaldatum zetten, tags verwijderen en terugzetten, images naar de repository kopiëren |
| **Beheer** | Alles van Schrijven, plus repository-instellingen, toegang, archiveren en herstellen, tags beschermen en vrijgeven |

Voor een build en voor een nieuwe organisatie heb je een systeembeheerder nodig. Voor spiegeling een eigenaar van de organisatie.

## Accounts voor automatisering en CI

Arsenal kent geen apart type robotaccount en heeft geen scherm om accounts aan te maken. Voor automatisering gebruik je een gewoon account, vaak een serviceaccount genoemd, dat een operator met de operator-CLI aanmaakt. De operator geeft ook de accountsleutel uit en kan die vernieuwen of het account uitschakelen. Zie [Beheer](/docs/administration/index).

Bestaat het account eenmaal, dan geef je het een rol zoals elk ander account: op de organisatie, op één repository of via een team. Kies het smalste recht dat volstaat, bijvoorbeeld **Schrijven** op de ene repository waar een pipeline naar pusht.

## Instellingen en standaardwaarden van de organisatie

Op **Instellingen** kan een eigenaar de **Beschrijving** en het **Opslagquotum in MiB** aanpassen. Met `0` is er geen grens. Hoe het gebruik wordt geteld, lees je in [Opslag en quota](/docs/containers/storage-and-quotas).

Standaardrechten zijn niet in te stellen. Dit zijn de standaardwaarden:

- Nieuwe repositories zijn privé. Alleen eigenaren, systeembeheerders en accounts met een recht zien ze.
- Organisatierollen gelden voor alle repositories. Een rol op de organisatie werkt dus als standaardrecht voor nieuwe repositories.
- Nieuwe repositories bewaren alle tags (er wordt niets opgeschoond) en accepteren pushes.
