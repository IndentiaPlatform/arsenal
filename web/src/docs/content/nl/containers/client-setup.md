---
title: "Client instellen: inloggen, pushen en pullen"
description: Inloggen met podman, docker of skopeo en images pushen of pullen op tag of digest.
order: 3
---

# Client instellen: inloggen, pushen en pullen

Het register spreekt de OCI Distribution API onder `/v2/`, op dezelfde host als de webapp. Elke client die die API en basic authentication ondersteunt, kan ermee werken.

> **Let op:** De eigen integratietests van Arsenal gebruiken skopeo en directe registeraanroepen, en de webapp toont podman-opdrachten. Andere OCI-clients gebruiken dezelfde API, maar vallen niet onder de tests van Arsenal.

## Voordat je begint

Je hebt nodig:

- de registerhost, dat is de hostnaam van de webapp (hieronder `<registry-host>`),
- een accountnaam en de bijbehorende accountsleutel, uitgegeven door een operator (zie [Beheer](/docs/administration/index)),
- een repository die al bestaat, met minstens **Lezen** om te pullen of **Schrijven** om te pushen.

Arsenal maakt geen repository aan bij de eerste push. Een push naar een onbekende repository geeft `404`.

> **Let op:** Registerclients loggen in met de accountsleutel via basic authentication. Arsenal heeft geen tokenservice, dus accounts die alleen via een identiteitsprovider inloggen, kunnen niet met een client inloggen. Vraag een operator om een account met sleutel voor CI en de command line.

## Inloggen

Geef de sleutel via standaardinvoer mee, zodat hij niet in je shellgeschiedenis belandt.

```sh
printf '%s' "$ARSENAL_KEY" | podman login <registry-host> --username <account> --password-stdin
```

```sh
printf '%s' "$ARSENAL_KEY" | docker login <registry-host> --username <account> --password-stdin
```

```sh
printf '%s' "$ARSENAL_KEY" | skopeo login <registry-host> --username <account> --password-stdin
```

Een verkeerd account of een verkeerde sleutel geeft `401 UNAUTHORIZED`. Het register antwoordt dan met de challenge `Basic realm="Arsenal"`.

## Een image pushen

Geef het lokale image de volledige verwijzing als tag en push het.

```sh
podman tag localhost/api:latest <registry-host>/<org>/<repo>:1.4.0
podman push <registry-host>/<org>/<repo>:1.4.0
```

Met docker:

```sh
docker tag api:latest <registry-host>/<org>/<repo>:1.4.0
docker push <registry-host>/<org>/<repo>:1.4.0
```

Voor een push heb je **Schrijven** nodig, en de repository mag niet alleen-lezen, gearchiveerd of een spiegeldoel zijn. Anders mislukt de push met `403 DENIED`.

Wat Arsenal bij een push controleert:

- Elke laag wordt bij het uploaden gehasht. Een digest die niet bij de inhoud past, wordt geweigerd met `400 DIGEST_INVALID`.
- Een manifest wordt alleen geaccepteerd als de config en alle lagen met dezelfde grootte naar dezelfde repository zijn geüpload.
- Geaccepteerde typen zijn het OCI-imagemanifest en de OCI-index, en het Docker schema 2-manifest en de Docker-manifestlijst. Andere typen worden geweigerd met `415`.
- Een push naar een beschermde tag wordt geweigerd met `409 CONFLICT`.

Uploads zijn te hervatten. Een client kan een laag in delen versturen, de huidige uploadpositie opvragen en daar verdergaan. Een uploadsessie hoort bij het account dat hem startte.

Blobs koppelen vanuit een andere repository (cross-repository mount) wordt niet aangeboden. Vraagt een client erom, dan start Arsenal een gewone upload en uploadt de client de laag.

## Een image pullen

Op tag:

```sh
podman pull <registry-host>/<org>/<repo>:<tag>
```

Op digest, waarmee je altijd precies hetzelfde image krijgt:

```sh
podman pull <registry-host>/<org>/<repo>@sha256:<digest>
```

De digest vind je op de tabbladen **Tags** en **Images**. Daar kun je ook een kant-en-klare pullopdracht kopiëren. Verlopen tags kun je niet pullen; hun images blijven op digest beschikbaar.

Een image met skopeo naar een lokale map kopiëren:

```sh
skopeo copy docker://<registry-host>/<org>/<repo>:<tag> dir:./image
```

En het terugzetten in een andere repository met behoud van de digests:

```sh
skopeo copy --preserve-digests dir:./image docker://<registry-host>/<org>/<other-repo>:<tag>
```

Een image kopiëren tussen repositories van dezelfde organisatie kan ook zonder client, met **Kopiëren naar** in de webapp. Zie [Images en kopiëren](/docs/containers/images#een-image-naar-een-andere-repository-kopiëren).

## Images voor meerdere platforms

Arsenal slaat naast losse manifesten ook image-indexen op (images voor meerdere platforms). Push eerst elk platformimage naar de repository en daarna de index die ernaar verwijst. Een index die verwijst naar een manifest dat nog niet in de repository staat, wordt geweigerd.

```sh
podman build --platform linux/amd64,linux/arm64 --manifest <registry-host>/<org>/<repo>:2.0 .
podman manifest push --all <registry-host>/<org>/<repo>:2.0
```

`--all` pusht de platformimages vóór de index; dat is de volgorde die Arsenal nodig heeft.

De webapp toont een index met de platforms van de onderliggende images en linkt naar elk onderliggend manifest.

## Gekoppelde artefacten en referrers

Een manifest met een `subject`-veld, zoals een handtekening, SBOM of attestatie, wordt opgeslagen als bijlage van het image waarnaar het verwijst. Dat image moet al in dezelfde repository staan.

Clients kunnen de bijlagen opvragen via de referrers-API:

```sh
curl -u <account>:"$ARSENAL_KEY" https://<registry-host>/v2/<org>/<repo>/referrers/sha256:<digest>
```

Het antwoord bevat elk manifest waarvan de subject die digest is. Filteren op `artifactType` wordt niet ondersteund. Arsenal stuurt bij een push geen `OCI-Subject`-header mee, dus sommige clients houden daarnaast een reservetag bij met de naam `sha256-<digest>`.

> **Waarschuwing:** Arsenal bewaart handtekeningen en attestaties als gewone artefacten en verifieert ze nooit. Zie [Niet beschikbaar](/docs/containers/not-available).

## Repositories en tags opvragen

```sh
curl -u <account>:"$ARSENAL_KEY" "https://<registry-host>/v2/_catalog?n=100"
curl -u <account>:"$ARSENAL_KEY" "https://<registry-host>/v2/<org>/<repo>/tags/list"
```

De catalogus toont alleen repositories die je mag lezen. De taglijst laat verlopen tags weg. Beide ondersteunen `n` (paginagrootte) en `last` (verder na deze naam). Arsenal stuurt geen `Link`-header mee; vraag de volgende pagina op met `last` gelijk aan de laatste naam die je kreeg.

## Een tag verwijderen vanuit een client

Het register accepteert een delete op een tagverwijzing:

```sh
curl -u <account>:"$ARSENAL_KEY" -X DELETE https://<registry-host>/v2/<org>/<repo>/manifests/<tag>
```

Verwijderen op digest wordt niet ondersteund en geeft `405`. Sommige clients, zoals `skopeo delete`, verwijderen op digest en mislukken dus. Verwijder tags daarom in de webapp; zie [Tags](/docs/containers/tags).

## Grenzen

| Onderdeel | Grens |
| --- | --- |
| Eén laag of blob | 1 GiB |
| Eén manifest | 4 MiB |
| Labels van één image | 64 KiB in totaal |
| Tagnaam | 128 tekens: letters, cijfers, `.`, `_`, `-`; niet beginnend met `.` of `-` |
| Imagenaam | Precies `<org>/<repo>` |

Het quotum van de organisatie geldt ook; zie [Opslag en quota](/docs/containers/storage-and-quotas). De foutcodes die een client kan tonen, staan in [Registerfouten](/docs/containers/errors).
