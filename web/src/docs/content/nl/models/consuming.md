---
title: Een vrijgegeven model gebruiken
description: Vrijgegeven modelversies vinden in de modelcatalogus en ze downloaden met de Hugging Face-tools of vanuit de browser.
order: 3
---

# Een vrijgegeven model gebruiken

Lezers vinden vrijgegeven modellen op **Modelcatalogus** (`/models`) en downloaden ze via de Hugging Face-API die Arsenal per repository aanbiedt.

Deze pagina geldt alleen voor de native backend.

## De modelcatalogus openen

**Modelcatalogus** staat in de linkerbalk als je geen beheerder bent. Kies een **Repository** uit de lijst. Daarin staat elke repository die je mag lezen. Mag je er geen enkele lezen, dan meldt de pagina **Geen leestoegang tot repositories**.

De kaart **Versies** toont de vrijgegeven versies van die repository. Versies die nog beoordeeld worden of die zijn ingetrokken, zie je niet.

Kies een versie voor de details, de bestandslijst en de controlesommen. Wat elk onderdeel betekent, lees je in [Beoordelen en vrijgeven](/docs/models/reviewing-and-releasing).

## Downloaden vanuit de browser

Open **Bestanden en controlesommen**. Bij een vrijgegeven versie is elke bestandsnaam een downloadlink. Vergelijk de SHA-256 onder elk bestand met het bestand dat je hebt ontvangen.

**Manifest JSON** downloadt het volledige manifest, met de commit en van elk bestand de grootte en de SHA-256.

## Downloaden met de Hugging Face-tools

Het beoordelingspaneel van een vrijgegeven versie toont de exacte commando's. Voor een repository met de naam `models` zien ze er zo uit:

```sh
export HF_ENDPOINT=https://arsenal.example.com/huggingface/models
bws run -- hf download team/model --revision 0123456789abcdef0123456789abcdef01234567
```

- `HF_ENDPOINT` is het adres van Arsenal plus `/huggingface/` en de repositorysleutel, zonder slash aan het eind.
- `HF_TOKEN` bevat je Arsenal-login en API-sleutel als `login:sleutel`, niet een token van een andere hub. Laat hem bij het uitvoeren uit je secretsmanager invullen, zoals `bws run` hierboven doet.
- Gebruik liever de exacte commit dan `main`. `main` verschuift als een beheerder een nieuwere versie vrijgeeft, en is niet beschikbaar als de versie waar hij naar wees is ingetrokken.

Bibliotheken die op de Hugging Face Hub-bibliotheek zijn gebouwd, zoals `transformers`, lezen dezelfde variabelen.

> **Let op:** Arsenal biedt alleen modellen aan. Datasets, Spaces en de zoek- en accountfuncties van de Hub zijn niet beschikbaar.

## Als een download mislukt

| Je ziet | Waarschijnlijke oorzaak |
|---|---|
| Niet gevonden voor het model | De versie is niet vrijgegeven, is ingetrokken, of je mag de repository niet lezen. |
| Niet gevonden voor `main` | De vrijgave waar `main` naar wees, is ingetrokken. Gebruik een commit-hash, of vraag om een nieuwe vrijgave. |
| Niet geautoriseerd | `HF_TOKEN` ontbreekt, klopt niet, of bevat een token van een andere hub. |
