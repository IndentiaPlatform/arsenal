---
title: Modellen
description: Wat de modelhub doet, wie welk scherm gebruikt en welke backend het ondersteunt.
order: 0
---

# Modellen

Arsenal bewaart ML-modellen als vastgepinde, beoordeelde versies. Een beheerder importeert een model op een exacte commit, controleert de bestanden en metadata, en geeft het vrij. Lezers downloaden daarna precies die versie met de gewone Hugging Face-tools.

## Wie doet wat

| Rol | Scherm | Wat je kunt doen |
|---|---|---|
| Beheerder | **Modelhub** (`/admin/models`) | Modellen importeren, versies beoordelen, vrijgeven en de vrijgave intrekken. |
| Lezer | **Modelcatalogus** (`/models`) | Vrijgegeven versies zien in repository's die je mag lezen, de bestanden controleren en ze downloaden. |
| Schrijver | **Modelcatalogus** | Daarnaast hashes van evaluatierapporten koppelen en modelbestanden uploaden vanuit een Hugging Face-client. |

Geïmporteerde versies blijven onzichtbaar voor lezers tot een beheerder ze vrijgeeft.

## Welke backend

De modelhub hoort bij de native IndentiaDB-backend.

Op de compatibiliteitsbackend zien beheerders onder **Beheer** in de groep **Register** nog steeds **Modelhub**, maar de server heeft geen modelhub. De pagina toont **Synchronisatie niet beschikbaar** en blijft leeg. Gebruik daar een Hugging Face-repository: zie [Hugging Face-repository's](/docs/models/huggingface-repositories).

Hoe je ziet op welke backend je werkt, lees je in [Backends en opslag](/docs/concepts/backends-and-storage).

## Pagina's in dit onderdeel

| Pagina | Waarover |
|---|---|
| [Een model importeren](/docs/models/importing) | Een model uit een toegestane bron synchroniseren naar een repository. |
| [Beoordelen en vrijgeven](/docs/models/reviewing-and-releasing) | Een versie controleren en daarna vrijgeven of de vrijgave intrekken. |
| [Een vrijgegeven model gebruiken](/docs/models/consuming) | Vrijgegeven modellen vinden en downloaden. |
| [Uploaden vanuit een Hugging Face-client](/docs/models/uploading) | Modelbestanden pushen met de Hugging Face-bibliotheek voor Python. |
| [Metadata, controles en evaluaties](/docs/models/metadata-and-evaluations) | Wat Arsenal uit de bestanden leest, de data-only-controle en hashes van evaluatierapporten. |
| [Hugging Face-repository's](/docs/models/huggingface-repositories) | Modellen proxyen en hosten op de compatibiliteitsbackend. |
