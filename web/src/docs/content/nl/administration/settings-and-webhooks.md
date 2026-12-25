---
title: Instellingen en webhooks
description: Waar de serverinstellingen van de IndentiaDB-runtime staan, en de instellings- en webhookschermen van de legacy-backend.
order: 7
---

# Instellingen en webhooks

## Op de IndentiaDB-runtime

De native runtime heeft geen instellingenscherm en geen webhooks. Alles wat hij nodig heeft, leest hij bij het starten uit omgevingsvariabelen: de tenant, de verbinding met IndentiaDB, de blobmap, de OIDC-issuer, modelbronnen en modelopslag. Wil je een instelling wijzigen, pas dan de omgeving aan en herstart de server. Zie [Configuratie](/docs/operations/configuration).

Meldingen van het containerregister verschijnen alleen in de browser; er gaat geen externe melding uit.

## Op de legacy-compatibiliteitsbackend

### Instellingen

**Instellingen** op `/admin/settings` is een overzicht van instellingen voor de hele site. Een pagina waarvan de server-endpoints ontbreken, toont **Niet beschikbaar op deze server**.

| Pagina | Route | Wat je instelt |
| --- | --- | --- |
| **Algemene instellingen** | `/admin/settings/general` | Servernaam en basis-URL, upload- en downloadlimieten, mappen downloaden, de prullenbak, logo, een banner en een bericht op de aanmeldpagina, en een schakelaar die alle replicatie stopt. |
| **Beveiligingsinstellingen** | `/admin/settings/security` | **Anonieme toegang toestaan**, het **Wachtwoordbeleid**, **Verlopen van wachtwoorden** en het **Vergrendelbeleid**. |
| **Mailserver** | `/admin/settings/mail` | De SMTP-server voor meldingen zoals wachtwoordherstel en verloopwaarschuwingen, met een testbericht. |
| **Uitgaande proxy's** | `/admin/settings/proxies` | Proxy's waarmee remote repositories en webhooks andere servers bereiken. |
| **Repository-indelingen** | `/admin/settings/layouts` | Hoe paden zich vertalen naar organisatie, module en versie, met een padtester. |
| **Eigenschapssets** | `/admin/settings/property-sets` | Benoemde groepen eigenschappen met hun type en toegestane waarden. |
| **Pakketinstellingen** | `/admin/settings/packages` | Schakelaars per pakkettype, de Maven-indexer en het herstellen van indelingen. |
| **Certificaten en sleutels** | `/admin/security/keys` | Ondertekensleutels, vertrouwde publieke sleutels en clientcertificaten voor remote repositories. |

### Webhooks

**Webhooks** op `/admin/webhooks` roepen een URL naar keuze aan als er iets gebeurt, bijvoorbeeld als een artefact wordt gedeployd of een build wordt geüpload.

- **Nieuwe webhook** opent de editor op `/admin/webhooks/new`: kies wat er wordt verstuurd, wanneer en waarheen. Een bestaande webhook opent op `/admin/webhooks/<sleutel>`.
- Het tabblad **Probleemoplossing** toont de laatste aflevering van elke webhook, met **HTTP-status** en **Afgeleverd** of **Mislukt**. Open **Alle gebeurtenissen** voor elke poging met verzoek, antwoord en fout.
- Een verwijderde webhook verstuurt geen nieuwe gebeurtenissen meer. Het afleverlogboek blijft bewaard.
