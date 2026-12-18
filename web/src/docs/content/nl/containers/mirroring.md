---
title: Spiegelen
description: Tags van een repository gelijk houden met een andere repository in dezelfde organisatie.
order: 8
---

# Spiegelen

Een spiegelregel kopieert tags van een bronrepository naar een doelrepository in dezelfde organisatie: direct, en daarna telkens als de bron verandert. Zo publiceer je een selectie van tags, bijvoorbeeld releasetags, voor een breder publiek zonder dat publiek toegang tot de bron te geven.

Spiegelen werkt alleen tussen repositories van dezelfde Arsenal-organisatie. Het haalt niets op uit een extern register en repliceert niet naar een andere locatie.

## Een spiegel instellen

Je moet eigenaar van de organisatie zijn.

1. Open de doelrepository en kies het tabblad **Spiegeling**.
2. Kies **Spiegel instellen**.
3. Kies de **Bronrepository**.
4. Vul een **Tagpatroon (* en ?)** in, bijvoorbeeld `v*` of `release-?.?`. `*` staat voor een willekeurige reeks tekens, `?` voor één teken. Met `*` spiegel je alle tags.
5. Kies **Synchroniseren**.

Arsenal kopieert de passende tags meteen en toont daarna de bron, het patroon, de status en het resultaat van de laatste synchronisatie: het tijdstip en hoeveel tags zijn gewijzigd en overgeslagen.

> **Waarschuwing:** Iedereen die het doel mag lezen, kan de gespiegelde images pullen. Passende tags die al in het doel bestaan, worden naar het image van de bron verplaatst.

## Hoe synchroniseren werkt

- Een synchronisatie kopieert elke passende, niet-verlopen brontag met image, lagen, onderliggende manifesten en vervaldatum.
- Daarna start elke wijziging van een brontag (push, nieuwe of verplaatste tag, terugzetten, kopiëren, gewijzigde vervaldatum, een tag beschermen, build) een synchronisatie van elke spiegel met die bron.
- Tags die in de bron verdwijnen, blijven in het doel staan. Verwijder ze daar als je ze kwijt wilt.
- Een beschermde tag in het doel die ergens anders naar wijst, wordt niet overschreven en telt als **overgeslagen**.
- Na elke synchronisatie geldt de retentie-instelling van het doel.
- Met **Synchroniseren** draai je op elk moment een volledige synchronisatie.

## Regels en beperkingen

- Een spiegeldoel accepteert geen directe pushes of tagwijzigingen. Het staat als **Alleen-lezen** in de webapp en clients krijgen `403 DENIED` bij een push.
- De bron mag zelf geen spiegeldoel zijn, en het doel mag geen bron van een andere spiegel zijn. Spiegels zijn niet te koppelen in een keten.
- Een repository kan zichzelf niet spiegelen.
- Het doel mag bij het instellen niet gearchiveerd of alleen-lezen zijn.
- Alleen eigenaren van de organisatie zien de spiegelregel. Andere lezers zien een alleen-lezen repository.

## Een spiegel pauzeren en stoppen

Pauzeren doe je op **Instellingen** van het doel: vink **Alleen-lezen. Blokkeer pushes en tagwijzigingen.** aan. De status wordt **Gepauzeerd** en wijzigingen in de bron worden niet meer gekopieerd. Een spiegel staat ook op **Gepauzeerd** zolang de bron gearchiveerd is. Vink alleen-lezen weer uit om verder te gaan; de volgende wijziging in de bron of **Synchroniseren** haalt de achterstand in.

Stoppen doe je met **Spiegel stoppen** en bevestigen. Het doel houdt zijn tags en images en accepteert weer pushes, tenzij je het alleen-lezen hebt gemaakt.

## In de logs

Een gewijzigde spiegelregel staat in het log als **Spiegel ingesteld**. Elke synchronisatie die tags wijzigde, staat bij het doel als **Tags gespiegeld**, met het aantal tags; de activiteitsgrafiek telt die als tagwijzigingen. In de taghistorie van het doel hebben de gewijzigde tags de actie **Tags gespiegeld**.
