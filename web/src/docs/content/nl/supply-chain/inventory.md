---
title: Een inventaris publiceren
description: Een inventaris van images, componenten, workloads en builds voorbereiden en publiceren als onveranderbare revisie.
order: 1
---

# Een inventaris publiceren

Een inventaris is een JSON-document dat op één moment beschrijft welke images er zijn, wat erin zit, waarop ze zijn gebouwd, waar ze draaien en welke builds ze hebben gemaakt. Arsenal slaat het op als graaf en draait de [rapporten over de toeleveringsketen](/docs/supply-chain/reports) erover.

De inventaris maak je met je eigen tools: een SBOM-generator, een scanner, je cluster en je CI. Arsenal controleert of hij volledig en samenhangend is, niet of de feiten erin kloppen.

## Publiceren vanuit de webapp

Je moet systeembeheerder zijn, en op de server moet een wachtrijworker draaien.

1. Upload het JSON-bestand van de inventaris naar een generieke bestandsrepository. Zie [Artefacten](/docs/artifacts/index).
2. Laat het bestand vrijgeven. Geüploade bestanden worden vastgehouden tot een operator ze vrijgeeft, en alleen een vrijgegeven of schoon bestand kan worden gepubliceerd.
3. Open [Taken](/admin/jobs). Vul onder **Bestandstaak** de **Repository**, het **Pad** en de **SHA-256** van het bestand in. Vanuit een zoekresultaat op de pagina Artefacten kun je ook **Taak** kiezen; dan staat dit formulier al ingevuld klaar.
4. Kies **Inventaris publiceren**.

De taak verschijnt onder **Wachtrij en historie**. Open hem om de status te volgen. Is hij voltooid, dan toont **Resultaat** de `revision`, het aantal opgeslagen `triples` en `capturedAt`. De revisie staat dan ook op [Toeleveringsketen](/admin/supply-chain).

**Integriteit controleren** in hetzelfde formulier leest het bestand alleen en vergelijkt de SHA-256. Het geeft niets vrij en publiceert niets.

Een operator kan een bestand ook direct publiceren met de operator-CLI (`publish SNAPSHOT.json`).

### Waarom publiceren mislukt

- Het bestand is niet vrijgegeven of schoon, is groter dan 16 MiB of is gewijzigd nadat je de SHA-256 invulde.
- De JSON voldoet niet aan de regels hieronder.

Een mislukte taak wordt tot drie keer opnieuw geprobeerd en daarna op `failed` gezet.

## Revisies

Elke publicatie wordt een **revisie**, met de SHA-256 van de opgeslagen inhoud als naam.

- Revisies veranderen nooit. Een nieuwe inventaris wordt een nieuwe revisie; oudere revisies blijven beschikbaar.
- Dezelfde inhoud nog eens publiceren geeft dezelfde revisie.
- Een revisie verwijderen kan niet in de webapp.
- Een revisie hoort bij één tenant en is alleen daar zichtbaar.

## Formaat van de inventaris

```json
{
  "capturedAt": "2026-12-17T12:00:00Z",
  "forbiddenLicenses": ["GPL-3.0-only"],
  "images": [
    {
      "digest": "sha256:<64 hex>",
      "name": "checkout:1.0",
      "status": "rejected",
      "findings": [],
      "bases": ["sha256:<digest van het basisimage>"],
      "direct": ["web"],
      "components": [
        {
          "ref": "web",
          "purl": "pkg:maven/example/web@1",
          "supplier": "Web",
          "licenses": ["MIT"],
          "findings": [],
          "dependsOn": ["log"]
        },
        {
          "ref": "log",
          "purl": "pkg:maven/org.apache.logging.log4j/log4j-core@2.14.1",
          "supplier": "Apache",
          "licenses": ["Apache-2.0"],
          "findings": ["CVE-2021-44228"],
          "dependsOn": []
        }
      ]
    }
  ],
  "workloads": [
    {
      "id": "eu/shop/deploy/checkout/app",
      "application": "Checkout",
      "environment": "production",
      "digest": "sha256:<64 hex>",
      "running": true
    }
  ],
  "builds": [
    { "id": "checkout/42", "digest": "sha256:<64 hex>" }
  ]
}
```

Het voorbeeld is ingekort: in een echte inventaris staat het basisimage ook onder `images`.

### Velden op het hoogste niveau

| Veld | Betekenis |
| --- | --- |
| `capturedAt` | Wanneer de gegevens zijn verzameld, als UTC-tijdstempel die eindigt op `Z` |
| `forbiddenLicenses` | Licentie-ID's die je beleid verbiedt; gebruikt door het licentierapport |
| `images` | Elk image waar de inventaris over gaat, ook basisimages |
| `workloads` of `clusters` | Waar images draaien; geef een van de twee |
| `builds` | Welke build welk image maakte |

### Images

| Veld | Betekenis |
| --- | --- |
| `digest` | `sha256:`-digest van het image; de sleutel die alles verbindt |
| `name` | Leesbare naam, bijvoorbeeld `checkout:1.0` |
| `status` | `approved`, `rejected` of `unknown`, zoals de publicerende partij besliste |
| `findings` | Bevinding-ID's die voor het image zelf gelden |
| `bases` | Digests van basisimages; elk moet ook onder `images` staan |
| `direct` | `ref`'s van de componenten waar het image direct van afhangt |
| `components` | Alle componenten in het image, direct en indirect |

In plaats van `direct` en `components` kun je een veld `bom` meegeven met een CycloneDX-JSON-document. Arsenal haalt daar dan componenten, leveranciers, licenties, afhankelijkheden en openstaande kwetsbaarheden uit:

- De hoofdcomponent van de SBOM is het image. Heeft die een SHA-256-hash, dan moet die gelijk zijn aan `digest`.
- Geneste componenten worden geweigerd; geef platte componenten met afhankelijkheden.
- Kwetsbaarheden met analysestatus `not_affected`, `false_positive`, `resolved` of `resolved_with_pedigree` worden overgeslagen. Andere kwetsbaarheden moeten de getroffen componenten noemen, zonder versiebereiken.
- Een component zonder leverancier krijgt leverancier `Unknown`.

### Componenten

| Veld | Betekenis |
| --- | --- |
| `ref` | ID van de component binnen dit image |
| `purl` | Package-URL met versie, zoals `pkg:npm/left-pad@1.3.0` |
| `supplier` | Wie de component levert |
| `licenses` | Licentie-ID's |
| `findings` | Bevinding-ID's, bijvoorbeeld CVE-nummers |
| `dependsOn` | `ref`'s van componenten waar deze van afhangt |

Een component hoort bij één image. Hetzelfde pakket in een ander image is een aparte component, omdat het daar andere afhankelijkheden, bevindingen of leveranciers kan hebben.

### Workloads

Geef een lijst `workloads` (zoals in het voorbeeld) of een lijst `clusters` met per cluster een `name`, een `environment` en de volledige Kubernetes-`PodList` in `pods`. Uit een podlijst bewaart Arsenal alleen draaiende containers, hun imagedigest (uit `imageID`) en de applicatienaam uit het label `app.kubernetes.io/part-of`, `app.kubernetes.io/name` of `app`. Podspecificaties, omgevingsvariabelen, annotaties en verwijzingen naar secrets worden niet opgeslagen.

De rapporten zien alleen de omgeving met precies de naam `production` als productie.

## Controles vóór het opslaan

Arsenal weigert de inventaris als:

- `capturedAt` geen UTC-tijdstempel is,
- een imagedigest geen `sha256:`-digest is, of twee keer voorkomt,
- een basisimage, workload of build verwijst naar een digest die niet onder `images` staat,
- basisimages een kringverwijzing vormen,
- een component niet bereikbaar is vanaf de directe componenten van het image,
- een `purl` geen versie heeft,
- een `status` niet `approved`, `rejected` of `unknown` is,
- een tekstwaarde leeg is, langer is dan 2048 tekens, spaties aan het begin of eind heeft of stuurtekens bevat,
- een podlijst onvolledig is of een draaiende container geen digest of applicatielabel heeft.

Deze controles voorkomen dat rapporten ongemerkt gegevens missen. Ze zeggen niets over de juistheid van bevindingen, licenties of statussen.
