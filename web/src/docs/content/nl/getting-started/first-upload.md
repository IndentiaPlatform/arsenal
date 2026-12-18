---
title: Je eerste upload en download
description: Upload een bestand naar een repository en download het weer, op beide backends.
order: 4
---

# Je eerste upload en download

Deze pagina loopt door één upload en één download in de webapp. Voor uploads vanuit buildtools gebruik je [Instellen](/docs/getting-started/set-me-up).

Voor een upload heb je schrijfrecht op de repository nodig, voor een download leesrecht. Weet je niet zeker welke rechten je hebt, zie dan [Rechten](/docs/concepts/permissions).

## Op de compatibiliteitsbackend

### Een bestand uploaden

1. Open [Artefacten](/artifacts) en kies links de repository. Uploaden kan alleen in repository's van de klasse **Lokaal** en **Gefedereerd**.
2. Open de map waar het bestand in moet. Het detailvenster rechts toont de repository.
3. Kies **Uploaden…**. Het venster **Uploaden naar** *repository* opent.
4. Controleer de **Doelmap**. Die begint bij de map waar je was; **(hoofdmap van de repository)** betekent de bovenkant van de repository.
5. Voeg eventueel **Properties** toe: een naam en een of meer waarden, gescheiden door komma's. Ze worden gezet op elk bestand dat je in dit venster uploadt.
6. Sleep bestanden naar het vlak **Sleep bestanden hierheen of klik om bestanden te kiezen om te uploaden**, of klik erop om bestanden te kiezen. Elk bestand wordt meteen geüpload.
7. Elk bestand toont **Uploaden…** en daarna **Geüpload**. **Geüpload (inhoud stond al op de server)** betekent dat de server dezelfde bytes al had en ze alleen heeft gekoppeld.

Voor Maven-, Ansible- en Chef-repository's kan het venster het pad voor je opbouwen; zie [Uploaden, downloaden en verwijderen](/docs/artifacts/upload-download-delete).

### Een bestand downloaden

1. Open in [Artefacten](/artifacts) de map en selecteer het bestand.
2. Kies in het detailvenster **Downloaden**.

Je kunt ook met de rechtermuisknop op een bestand in de mappenlijst klikken en **Downloaden** kiezen. Een map download je als één archief met **Downloaden als zip**.

## Op de native backend

### Een bestand uploaden

De kaart **Upload** staat onderaan de pagina [Artefacten](/). Je ziet hem alleen als je schrijfrecht hebt op minstens één repository.

1. Vul de sleutel van de **Repository** in.
2. Vul eventueel een **Doelpad** in, zoals `tools/demo.bin`. Laat het leeg om de bestandsnaam te gebruiken.
3. Kies het **Bestand**. Het maximum is 1 GiB.
4. Kies **Upload**. Arsenal berekent eerst in je browser de SHA-256 van het bestand en uploadt het daarna met die checksum.

Als het klaar is, zie je het pad, **Wacht op scan** en de SHA-256.

> **Let op:** Een nieuw bestand kun je nog niet downloaden. Het begint met status `unscanned` en wordt beschikbaar nadat een operator het vrijgeeft. Uploaden naar een pad waar al een bestand staat, mislukt; kies een ander pad.

### Een bestand downloaden

1. Zoek het bestand bij **Bestand zoeken** op de pagina [Artefacten](/).
2. Kies in de tabel **Bestanden** de knop **Download** in de rij van het bestand.

**Download** verschijnt alleen bij bestanden die je mag downloaden, zoals bestanden met status `released` of `clean`.

## Volgende stappen

- [Stel je client in](/docs/getting-started/set-me-up) om vanaf de opdrachtregel te uploaden en te downloaden.
- Lees [Uploaden, downloaden en verwijderen](/docs/artifacts/upload-download-delete) over kopiëren, verplaatsen, verwijderen en de prullenbak.
