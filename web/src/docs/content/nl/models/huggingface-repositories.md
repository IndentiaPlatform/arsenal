---
title: Hugging Face-repository's
description: Modellen proxyen, hosten en downloaden via een Hugging Face-repository op de compatibiliteitsbackend.
order: 6
---

# Hugging Face-repository's

De compatibiliteitsbackend heeft geen modelhub. Wel kan hij modellen bewaren in repository's van het pakkettype `huggingface`. Die spreken genoeg van de Hugging Face Hub-API voor het commando `hf`, de bibliotheek `huggingface_hub` en bibliotheken die daarop zijn gebouwd, zoals `transformers`.

Er zijn drie soorten:

| Soort | Wat het doet |
|---|---|
| Remote | Proxyt `https://huggingface.co` (of een andere hub). Bestanden worden bij het eerste gebruik opgehaald en daarna uit de cache geleverd. |
| Lokaal | Bevat modellen die je zelf uploadt. |
| Virtueel | Groepeert lokale en remote repository's, alleen voor het downloaden van bestanden. |

Een beoordeling of vrijgave is hier niet nodig: een bestand is beschikbaar zodra het in de cache staat of is geüpload.

## De repository aanmaken

Het formulier voor een nieuwe repository in de webapp biedt het pakkettype Hugging Face niet aan. Een beheerder maakt de repository aan via de API. Zie de [API-naslag](/docs/reference/api) en [Beheer](/docs/administration/index).

Gebruik voor een remote het kale adres van de hub, zoals `https://huggingface.co`, zonder pad.

> **Let op:** Voor afgeschermde of privémodellen op de hub heeft de remote repository een eigen hubtoken nodig, ingesteld door een beheerder. Het token dat je naar Arsenal stuurt, wordt nooit doorgegeven. Iedereen die de remote mag lezen, kan dan downloaden wat dat hubtoken kan zien. Beperk dus wie hem mag lezen.

## Modellen downloaden

Laat de client naar de repository wijzen, inclusief `/huggingface/` en de repositorysleutel, zonder slash aan het eind:

```sh
export HF_ENDPOINT=https://arsenal.example.com/huggingface/hf-remote
bws run -- hf download sentence-transformers/all-MiniLM-L6-v2
```

`HF_TOKEN` moet een Arsenal-API-token bevatten, geen token van huggingface.co. Een token met leesrechten is genoeg. Voor een openbare repository mag je hem leeg laten.

> **Let op:** Laat geen huggingface.co-token in `HF_TOKEN` staan, of in het cachebestand van een eerdere `hf auth login`, terwijl `HF_ENDPOINT` naar Arsenal wijst. De client stuurt dat token naar Arsenal, en Arsenal weigert het.

In Python:

```python
from huggingface_hub import hf_hub_download, snapshot_download

path = hf_hub_download("gpt2", "config.json")
local_dir = snapshot_download("sentence-transformers/all-MiniLM-L6-v2", revision="main")
```

## Uploaden naar een lokale repository

De commit-API van de Hub is niet beschikbaar, dus `upload_file`, `upload_folder` en `create_commit` werken hier niet. Upload bestanden één voor één via de eigen route van Arsenal, met de bestandsnaam in de header `X-Filename`:

```sh
bws run -- sh -c 'curl -fS -X POST \
  -H "Authorization: Bearer $ARSENAL_TOKEN" \
  -H "X-Filename: config.json" \
  --data-binary @config.json \
  https://arsenal.example.com/huggingface/hf-local/api/models/my-org/my-model/upload/main'
```

- Het token heeft schrijfrechten op de repository nodig.
- Een bestand is hoogstens 10 GiB, tenzij de serverbeheerder die grens heeft aangepast.
- Een bestand kun je niet vervangen: uploaden naar een pad waar al een bestand staat, mislukt met een conflict.
- Upload elk bestand van een revisie naar die revisie.

Geüploade pickle-, safetensors- en GGUF-bestanden worden gecontroleerd door de scanner voor modelbestanden. Bestanden die een remote ophaalt, worden nog niet gescand. Zie [Toeleveringsketen](/docs/supply-chain/index).

## Beperkingen

- Alleen modellen. Datasets en Spaces werken niet via `HF_ENDPOINT`.
- Geen zoek- of accountfuncties van de Hub. Modellen opvragen geeft alleen wat de repository bevat; een remote geeft een lege lijst.
- Een virtuele repository levert alleen downloads van bestanden met een bekende naam. `hf download` en `snapshot_download` mislukken erop, omdat ze eerst om modelinformatie vragen. Laat die naar de lokale of remote repository wijzen.
- Probeert een client het Xet-overdrachtsprotocol en mislukt dat, zet dan `HF_HUB_DISABLE_XET=1`.
