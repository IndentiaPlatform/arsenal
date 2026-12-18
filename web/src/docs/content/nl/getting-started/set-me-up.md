---
title: Instellen
description: Haal de clientconfiguratie op voor een repository of voor build-info, met of zonder nieuw token.
order: 5
---

# Instellen

**Instellen** geeft je kant-en-klare configuratie voor de client van een repository: `settings.xml` voor Maven, `.npmrc` voor npm, `pip.conf` voor pip, `docker login` voor container-images, enzovoort. Je kopieert de fragmenten naar je tools.

> **Let op:** **Instellen** bestaat op de compatibiliteitsbackend. Op de native backend vind je clientvoorbeelden in [Bestanden op de native backend](/docs/artifacts/native-registry) en [Een vrijgegeven model gebruiken](/docs/models/consuming).

## De wizard openen

Je opent hem op drie plekken:

- het item **Instellen** in de linkerbalk of onderaan de zijbalk;
- **Instellen** in het gebruikersmenu;
- de knop **Instellen** in het detailvenster van een repository in [Artefacten](/artifacts). Dan opent de wizard met die repository al gekozen.

## De configuratie ophalen

1. Kies bij **Instellen voor** een repository. De repository's zijn gegroepeerd per pakkettype. Je kunt ook **Build-info uploaden** kiezen om het uploaden van build-informatie in te stellen.
2. Zet eventueel **Een token aanmaken en in de fragmenten zetten** aan. Arsenal maakt dan een token voor je account, 30 dagen geldig, en vult het in. Anders staat er `<TOKEN>` waar je token hoort.
3. Kopieer de fragmenten uit de tabbladen:
   - **Configureren**: zet dit eenmalig in je clientconfiguratie.
   - **Ophalen**: zo download je uit de repository. Je hebt leesrecht nodig.
   - **Deployen**: zo upload je naar de repository. Je hebt deployrecht nodig.

Voor build-info heten de tabbladen **Configureren** en **Uploaden**.

> **Let op:** Het aangemaakte token staat alleen in deze fragmenten. Kopieer het voordat je het venster sluit; je kunt het niet nog eens laten zien. Je kunt het later intrekken via **Toegangstokens** in het gebruikersmenu.

## Welk adres de fragmenten gebruiken

De fragmenten gebruiken de basis-URL van de server als die is ingesteld en je hem mag lezen. Anders gebruiken ze het adres van de pagina waarop je zit, en de wizard zegt dat: *Er is geen basis-URL ingesteld (of je mag hem niet lezen), dus de fragmenten gebruiken het adres van deze pagina*. Controleer of je buildmachines dat adres kunnen bereiken.

Voor een gefedereerde repository gebruiken de fragmenten het lid van de federatie op deze server.

## Repository's zonder tabblad Deployen

| Repository | Wat de wizard toont |
|---|---|
| Remote | *Een remote repository cachet zijn upstream; je kunt er niets naartoe deployen.* |
| Virtueel zonder standaard deployrepository | *Deze virtuele repository heeft geen standaard deployrepository, dus je kunt er niets via deployen.* |
| Virtueel met een standaard deployrepository | Deployfragmenten die naar die lokale repository wijzen. |

## Fragmenten per pakkettype

De wizard heeft eigen fragmenten voor Maven en Gradle, npm, PyPI, Docker en OCI, Helm, Go, Cargo, NuGet, Terraform en agent-plugins. Elk ander pakkettype krijgt algemene fragmenten voor `curl` en `~/.netrc`. Elk doel krijgt ook een fragment **CLI** dat de server registreert onder de naam `arsenal`.

Zie [Pakketformaten en clients](/docs/artifacts/package-formats) voor elk formaat met voorbeelden.
