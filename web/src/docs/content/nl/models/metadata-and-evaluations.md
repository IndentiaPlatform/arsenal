---
title: Metadata, controles en evaluaties
description: Wat Arsenal uit modelbestanden leest, welke bestanden de data-only-controle toelaat en hoe je evaluatierapporten koppelt.
order: 5
---

# Metadata, controles en evaluaties

Deze pagina gaat over de modelhub op de native backend.

## Metadata

Bij het importeren of uploaden van een versie leest Arsenal de configuratie van het model en de headers van de gewichtsbestanden. Wat het vindt, staat in het beoordelingspaneel:

- architectuur, datatype, kwantisatie en licentie, als de bestanden die noemen;
- **Bestanden met gewichten**: het aantal gewichtsbestanden;
- **tensorelementen**: het totale aantal elementen in de gewichtstensoren.

Het aantal tensorelementen komt uit de bestandsheaders. Het kan afwijken van het aantal trainbare parameters dat een modelkaart noemt.

## De data-only-controle

Elke versie doorloopt het controleprofiel `data-only-v1`, dat onder **Controles** staat. Het laat alleen databestanden toe en weigert de hele versie als er een ander bestand in zit.

Toegestane bestanden:

| Soort | Extensies of namen |
|---|---|
| Gewichten | `.safetensors`, `.gguf` |
| Configuratie en tekst | `.json`, `.txt`, `.md`, `.yaml`, `.yml`, `.jinja` |
| Tokenizers | `.model`, `.tiktoken`, `merges.txt` |
| Afbeeldingen | `.png`, `.jpeg`, `.jpg`, `.webp` |
| Repositorybestanden | `.gitattributes`, `.gitignore`, `LICENSE`, `NOTICE` |

Gewichten op basis van pickle (zoals `.bin`, `.pt`, `.ckpt`) en Python-bestanden worden geweigerd, ook als er safetensors-versies van dezelfde gewichten naast staan. Importeer een revisie van het model met alleen databestanden.

Arsenal controleert daarnaast de opbouw van safetensors-headers en de basisheader van GGUF-bestanden.

> **Let op:** Slagen voor de controle betekent dat de bestanden data zijn in een bekend formaat. Het betekent niet dat het model veilig is, dat de licentie je gebruik toestaat of dat het geschikt is voor een taak. Arsenal voert nooit modelcode uit.

## Evaluatierapporten

Arsenal draait geen benchmarks of evaluaties en heeft geen benchmarkscherm. Een evaluatietool draait elders, bewaart zijn eigen rapport en koppelt de SHA-256 van dat rapport als bewijs aan de versie.

Zo koppel je een rapport met de hand:

1. Open de versie. Je hebt `write` nodig op de repository, of je bent beheerder.
2. Open **Rapport koppelen**.
3. Vul een **Profiel** in: de naam van de evaluatie, bijvoorbeeld `code-review-v1`.
4. Vul de **SHA-256 van rapport** in: 64 hexadecimale tekens in kleine letters.
5. Kies **Bewijs toevoegen**. Het paneel meldt **Gekoppeld**.

Alleen de hash wordt opgeslagen, samen met wie hem koppelde en wanneer. Koppel je hetzelfde rapport opnieuw voor hetzelfde profiel, dan verandert er niets. Een versie bevat hoogstens 128 rapporten.

> **Let op:** Een rapporthash is een verwijzing, geen bewijs. Hij kan een model niet vrijgeven of intrekken, en een vrijgegeven model is niet goedgekeurd voor elke taak.
