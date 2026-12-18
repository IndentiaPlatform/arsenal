---
title: De werkplek
description: De kopbalk, de linkerbalk, de zijbalk, het projectbereik, het thema en de taalkeuze.
order: 2
---

# De werkplek

Elke pagina van Arsenal heeft hetzelfde kader: een kopbalk bovenaan, een smalle balk en een zijbalk links, en de pagina zelf met een kruimelpad erboven. De voettekst toont de versie van Arsenal.

## Kopbalk

Van links naar rechts:

| Onderdeel | Wat het doet |
|---|---|
| Arsenal-logo | Opent de startpagina en houdt het huidige projectbereik vast. |
| Zijbalkknop | Toont of verbergt de zijbalk. Arsenal onthoudt je keuze op dit apparaat. |
| **Projectbereik** | Beperkt lijstpagina's tot één project, of toont **Alle projecten**. Alleen op de compatibiliteitsbackend. Zie *Projectbereik* hieronder. |
| Zoeken | Zoekt in artefacten, pakketten, builds of release bundles. Zie [Dingen vinden](/docs/getting-started/finding-things). |
| Taalknop (**EN** of **NL**) | Wisselt tussen Engels en Nederlands. |
| Themaknop | Wisselt tussen het donkere thema (standaard) en het lichte thema. |
| Gebruikersmenu (je initialen) | **Profiel bewerken**, **Token genereren**, **Toegangstokens**, **Instellen** en **Uitloggen**. Op de native backend alleen **Uitloggen**. |

Op een smal scherm verhuizen de linkerbalk en de zijbalk naar een menu achter de knop helemaal links in de kopbalk.

## Linkerbalk en zijbalk op de compatibiliteitsbackend

De linkerbalk wisselt tussen werkruimtes; de zijbalk toont de pagina's van de huidige werkruimte.

- **Platform**: **Overzicht**, **Artefacten**, **Pakketten**, **Builds**, **Releaselevenscyclus** en **Zoeken**. Beheerders zien hier ook de groepen **Register** en **Toeleveringsketen**.
- **Beheer** (alleen beheerders): ingedeeld in **Register**, **Toeleveringsketen**, **Identiteit en toegang**, **Projecten**, **Beheer** en **Systeem**.
- **AQL** opent de [AQL-querypagina](/docs/artifacts/aql).
- **Instellen** opent de [wizard voor clientconfiguratie](/docs/getting-started/set-me-up).
- **Servicestatus** (alleen beheerders) opent de pagina met de status van de services.
- **Inklappen** onderaan de linkerbalk toont of verbergt de namen bij de pictogrammen.

Onderaan de zijbalk brengt een link je van **Platform** naar **Beheer** en terug.

### De pagina Overzicht

[Overzicht](/) is de startpagina. Je ziet of de service **Online** is, de serverversie, met wie je bent ingelogd en de kerncijfers: **Repositories** en **Pakketformaten** voor iedereen, plus **Artefacten** en **Opslag gebruikt** voor beheerders. Daaronder staan de grootste repositories, de verdeling over **Repositorytypen** en de **Recente builds**. Beheerders kunnen met **Nieuwe repository** een repository maken en zien een lijstje **Aan de slag** (**Maak een repository**, **Voeg gebruikers toe**, **Stel de basis-URL in**) tot ze **Verbergen** kiezen.

## Linkerbalk op de native backend

De native backend heeft één linkerbalk. De zijbalk deelt dezelfde pagina's in groepen in:

| Groep | Pagina's |
|---|---|
| Registry | **Artefacten**; **Modelhub** voor beheerders, **Modelcatalogus** voor alle anderen |
| Containers | **Organisaties**, **Containerrepositories**, **Builds**, **Gebruikslog** |
| Operaties | **Toeleveringsketen** en **Taken** (alleen beheerders) |
| Identiteit | **Mijn toegang**; **Identiteitsproviders** voor beheerders |

Andere adressen tonen **Niet beschikbaar op deze server** met een link terug naar de artefacten. Zie [Containers](/docs/containers/index) en [Toeleveringsketen](/docs/supply-chain/index) voor die onderdelen.

## Projectbereik

Op de compatibiliteitsbackend beperkt het veld **Projectbereik** in de kopbalk de lijstpagina's (artefacten, pakketten, builds, zoeken en de meeste beheerlijsten) tot de repository's en items van één project. Kies **Alle projecten** om alles te zien wat je mag lezen.

Het bereik staat in het adres als `?project=<key>`, dus een link die je deelt, opent met hetzelfde bereik. Het kruimelpad toont de projectsleutel zolang er een bereik actief is. De modelhub negeert het bereik.

## Taal

Kies de taalknop in de kopbalk om tussen Engels en Nederlands te wisselen. De knop toont de huidige taal (**EN** of **NL**). Arsenal bewaart je keuze op dit apparaat. Zonder bewaarde keuze volgt Arsenal de taal van je browser: Nederlands bij een Nederlandstalige browser, anders Engels.

Het grootste deel van de interface is vertaald. Een paar schermen zijn nog alleen Engels, zoals het instellen van tweestapsverificatie bij het inloggen. Inhoud die van de server komt, zoals foutmeldingen en beschrijvingen van repository's, verschijnt zoals de server die stuurt.

## Thema

Arsenal start in het donkere thema. De themaknop wisselt naar het lichte thema en terug; de keuze wordt op dit apparaat bewaard.

## Paginatitels en kruimelpad

Het kruimelpad boven elke pagina toont de werkruimte en de pagina. Het browsertabblad toont de paginatitel gevolgd door "· Arsenal". Dat helpt als je meerdere tabbladen met Arsenal open hebt.
