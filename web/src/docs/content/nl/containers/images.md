---
title: Images en kopiëren
description: Manifesten, lagen, platforms, labels, onderliggende manifesten en bijlagen bekijken, en een image naar een andere repository kopiëren.
order: 5
---

# Images en kopiëren

Het tabblad **Images** toont elk manifest in de repository, met of zonder tag. Een image blijft hier staan nadat de laatste tag is verwijderd of opgeschoond, en je kunt het nog steeds op digest pullen.

## De imagelijst

Zoek met **Zoek in images** op digest, platform, tag of labelwaarde. Images staan op volgorde van opslag, nieuwste eerst.

| Kolom | Betekenis |
| --- | --- |
| Digest | Verkorte digest; linkt naar de imagepagina |
| Tags | Tags die nu naar het image wijzen |
| Platform | `os/architectuur`, de platforms van een index, of het artefacttype bij artefacten die geen image zijn |
| Lagen | Aantal lagen, zonder de config |
| Grootte | Config en lagen; bij een index het totaal van de onderliggende images |
| Opgeslagen | Wanneer het manifest voor het eerst is opgeslagen; bij een gekopieerd of gespiegeld image het tijdstip in de bronrepository |

## De imagepagina

Open een image vanuit de lijst, een tag of een digestlink. De pagina toont:

- het platform, de grootte en het mediatype, bijvoorbeeld `application/vnd.oci.image.manifest.v1+json`,
- een pullopdracht op digest, zoals `podman pull <registry-host>/<org>/<repo>@sha256:<digest>`,
- de tags die ernaar wijzen,
- bij een index: een link naar elk onderliggend manifest met zijn platform,
- bij een bijlage: **Subject**, het image waar de bijlage bij hoort,
- **Labels**: de labels uit de imageconfig, als `sleutel = waarde`,
- **Bijlagen en attestaties**: manifesten in deze repository met dit image als subject, met hun artefacttype,
- **Gepubliceerde inventaris**, alleen voor systeembeheerders,
- **Manifest**: het opgeslagen manifest als JSON.

Platform en labels komen bij de push uit de imageconfig. Arsenal leest `os`, `architecture` en `config.Labels`; andere velden uit de config worden niet geïnterpreteerd.

> **Let op:** In het blok met bijlagen staat altijd "Geen scanstatus of handtekening geverifieerd." Arsenal toont bijlagen, maar draait geen scanners en verifieert geen handtekeningen. **Gepubliceerde inventaris** toont alleen gegevens die iemand voor deze digest heeft gepubliceerd. Zie [Inventaris bij containerimages](/docs/supply-chain/image-evidence).

## Een tag aan dit image hangen

Kies **Tag toevoegen**, vul de **Tag** in en kies **Opslaan**. Bestaat er al een tag met die naam, dan verhuist die naar dit image. Zie [Tags](/docs/containers/tags).

## Een image naar een andere repository kopiëren

Met **Kopiëren naar** kopieer je een image naar een andere repository van dezelfde organisatie en geef je het daar een tag. Je hebt leesrechten op de bron nodig en schrijfrechten op het doel.

1. Open de imagepagina.
2. Kies **Kopiëren naar**.
3. Kies bij **Repository** het doel en vul de **Tag** in.
4. Kies **Opslaan**.

De lijst toont alleen repositories in dezelfde organisatie waar je naar mag schrijven en die niet gearchiveerd, alleen-lezen of een spiegeldoel zijn. Is er geen enkele, dan verschijnt de knop niet.

Arsenal kopieert het image met alles wat het nodig heeft: de lagen, de onderliggende manifesten van een index en het subject waar het aan hangt. Bijlagen die naar het image wijzen (handtekeningen, SBOM's) gaan niet mee. Inhoud die al in het doel staat, wordt niet dubbel opgeslagen en telt één keer mee voor het quotum van de organisatie.

De kopie verschijnt als **Gekopieerd** in de activiteit en als `copy` in de taghistorie van het doel. Kopiëren tussen organisaties doe je met een client zoals skopeo; zie [Client instellen](/docs/containers/client-setup#een-image-pullen).

## Images verwijderen

Een image of de lagen ervan kun je niet verwijderen, alleen tags. Zie [Opslag en quota](/docs/containers/storage-and-quotas).
