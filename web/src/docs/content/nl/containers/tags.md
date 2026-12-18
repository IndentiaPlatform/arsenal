---
title: Tags
description: Tags van een repository aanmaken, verplaatsen, laten verlopen, beschermen, verwijderen en filteren.
order: 4
---

# Tags

Een tag is een naam die naar één imagedigest wijst. Tags kunnen verschuiven, digests nooit. Het tabblad **Tags** van een repository toont elke tag met digest, platform, grootte, laatste wijziging, het account dat die wijziging deed en de vervaldatum.

## Een tag zoeken

- Typ in het zoekveld (**Tag, platform of digest**) om te zoeken op tagnaam, digest, account of platform.
- Kies in de lijst **Status** voor **Alle tags**, **Actief**, **Beschermd** of **Verlopen**.

Tags staan op volgorde van laatste wijziging, nieuwste eerst. Een slotje markeert een beschermde tag. Kies een tagnaam of digest om het image te openen.

Bij tags die niet verlopen zijn, kopieert de knop naast de naam een pullopdracht zoals `podman pull <registry-host>/<org>/<repo>:<tag>`.

## Wie tags mag wijzigen

Voor aanmaken, verplaatsen, laten verlopen, verwijderen en terugzetten heb je **Schrijven** nodig op een repository die niet alleen-lezen is. Voor beschermen en vrijgeven heb je **Beheer** nodig. Wie alleen mag lezen, ziet een link **Details** in plaats van de acties.

## Een tag aanmaken

1. Open het tabblad **Tags** en kies **Nieuwe tag**.
2. Kies het **Image** op digest en platform.
3. Vul de **Tag** in en kies **Opslaan**.

De knop **Nieuwe tag** verschijnt zodra de repository minstens één image heeft. Wil je een tag aan een bepaald image hangen, kies dan **Tag toevoegen** op een rij met die digest, of op de imagepagina.

Een tagnaam is hooguit 128 tekens: letters, cijfers, `.`, `_` en `-`. Hij begint niet met `.` of `-`.

## Een tag verplaatsen

Gebruik **Nieuwe tag** of **Tag toevoegen** met de naam van een bestaande tag. De tag verhuist dan naar het image dat je koos. De vorige digest blijft in de [taghistorie](/docs/containers/tag-history) staan, zodat je hem kunt terugzetten.

Een push met een bestaande tagnaam verplaatst de tag op dezelfde manier.

Bij verplaatsen vervalt de vervaldatum van de tag. Een beschermde tag kun je niet verplaatsen.

## Een vervaldatum zetten of wissen

1. Kies **Vervaldatum** op de rij van de tag.
2. Kies een datum en tijd in **Lokale tijd**, of laat het veld leeg om de vervaldatum te wissen.
3. Kies **Opslaan**.

Het tijdstip moet in de toekomst liggen. Is het verstreken, dan krijgt de tag de badge **Verlopen** en:

- geeft pullen op die tag `404`,
- staat de tag niet meer in de taglijst van het register en niet in de tellingen,
- staat de tag nog wel onder het filter **Verlopen**, waar je hem kunt verwijderen of opnieuw kunt instellen,
- blijft het image zelf op digest beschikbaar.

Een vervaldatum zet je per tag in de webapp. Imagelabels doen dat niet.

## Een tag beschermen

Een beschermde tag ligt vast tot een beheerder hem vrijgeeft.

1. Kies **Beschermen** op de rij van de tag en bevestig.

Een beschermde tag:

- verliest zijn vervaldatum,
- kan niet worden verplaatst, verwijderd, teruggezet of van een vervaldatum voorzien,
- wordt overgeslagen door retentie en spiegelsynchronisatie,
- laat een push naar die tag mislukken met `409 CONFLICT`.

Met **Vrijgeven** hef je de bescherming op.

## Een tag verwijderen

1. Kies **Verwijderen** op de rij van de tag.
2. Bevestig.

Alleen de tag verdwijnt. Het image en de lagen blijven in de repository, zijn op digest te pullen en tellen mee voor de opslag. De verwijdering staat in de [taghistorie](/docs/containers/tag-history), waar je de tag kunt terugzetten.

Heeft iemand de tag verplaatst nadat je pagina was geladen, dan wordt het verwijderen geweigerd met "Naam in gebruik, tag beschermd of gegevens gewijzigd. Controleer en probeer opnieuw." en wordt de lijst opnieuw geladen. Bekijk eerst de nieuwe stand voordat je het nog eens probeert.

Beschermde tags kun je niet verwijderen. Een tag verwijderen via de register-API staat in [Client instellen](/docs/containers/client-setup#een-tag-verwijderen-vanuit-een-client).

## Naslag

| Kolom | Betekenis |
| --- | --- |
| Tag | Tagnaam; slotje als hij beschermd is |
| Digest | Verkorte imagedigest; linkt naar het image |
| Platform | `os/architectuur` uit de imageconfig, of de platforms van een index |
| Grootte | Totale grootte van config en lagen |
| Gewijzigd | Tijdstip van de laatste wijziging en het account dat die deed |
| Verloopt | Vervaltijd, **Verlopen**, of `—` |
| Acties | **Tag toevoegen**, **Beschermen** of **Vrijgeven**, **Vervaldatum**, **Verwijderen** |
