---
title: Uploaden vanuit een Hugging Face-client
description: Modelbestanden naar een Arsenal-repository pushen met de Hugging Face-bibliotheek voor Python, en wat er daarna mee gebeurt.
order: 4
---

# Uploaden vanuit een Hugging Face-client

Naast importeren uit een bron kun je modelbestanden ook rechtstreeks in een Arsenal-repository zetten met de Hugging Face-bibliotheek voor Python. Elke upload wordt een versie die op beoordeling wacht, net als een import.

Deze pagina geldt alleen voor de native backend. Voor de compatibiliteitsbackend, zie [Hugging Face-repository's](/docs/models/huggingface-repositories).

## Voordat je begint

- Je hebt een Arsenal-account nodig met `read` en `write` op de doelrepository. Gebruik voor geautomatiseerde uploads een apart account.
- De serverbeheerder moet het publieke adres van Arsenal voor modeluploads hebben ingesteld. Mislukken uploads met een fout over uploadadressen, vraag het dan de serverbeheerder. Zie [Operatie](/docs/operations/index).
- Zet het Xet-overdrachtsprotocol uit met `HF_HUB_DISABLE_XET=1`. Arsenal ondersteunt alleen de gewone LFS-overdracht.

## De client instellen

Zet de waarden in je omgeving. Haal het token uit je secretsmanager in plaats van het in een bestand te zetten:

```sh
HF_ENDPOINT=https://arsenal.example.com/huggingface/models
HF_HUB_DISABLE_XET=1
HF_TOKEN=<login>:<api-sleutel>
```

`HF_TOKEN` bevat je Arsenal-login en API-sleutel als `login:sleutel`.

## Een map uploaden

Sla dit op als `upload.py`:

```python
from dotenv import load_dotenv
load_dotenv()
from huggingface_hub import HfApi

api = HfApi()
api.create_repo("team/model", private=True, exist_ok=True)
result = api.upload_folder(repo_id="team/model", folder_path="./weights")
print(result.oid)
```

Voer het uit met de secrets ingevuld:

```sh
python upload.py
```

De afgedrukte waarde is de commit van de nieuwe versie.

## Wat er met een upload gebeurt

- Elke upload is een commit op `main` die begint bij de laatst vrijgegeven `main`-versie. Niet-vrijgegeven uploads stapelen niet op; upload bestanden die bij elkaar horen in één commit.
- `upload_file` en `create_commit` werken ook, inclusief het verwijderen van bestanden uit een model.
- De nieuwe versie verschijnt op **Modelhub** met de status **te beoordelen**. Een beheerder moet hem vrijgeven voordat lezers hem zien. Zie [Beoordelen en vrijgeven](/docs/models/reviewing-and-releasing).
- Dezelfde data-only-controle als bij imports geldt. Zie [Metadata, controles en evaluaties](/docs/models/metadata-and-evaluations).

## Grenzen

| Grens | Waarde |
|---|---|
| Bestand dat direct in een commit wordt meegestuurd | 1 MiB |
| Commitverzoek | 32 MiB |
| Geldigheid van een uploadlink voor grote bestanden | 6 uur |

Grote bestanden gaan via de LFS-uploadlinks, dus de grenzen voor direct meegestuurde bestanden gelden alleen voor kleine bestanden zoals configuratie- en tokenizerbestanden.

> **Let op:** Arsenal biedt voor modellen geen Git over HTTP aan, en ook geen datasets of Spaces. Gebruik de Python-bibliotheek zoals hierboven.
