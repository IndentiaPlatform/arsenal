---
title: Installatie
description: Arsenal op IndentiaDB bouwen, verpakken en starten, met de webclient achter een reverse proxy.
order: 2
---

# Installatie

Deze pagina installeert de IndentiaDB-runtime. Je hebt nodig:

- een IndentiaDB-endpoint dat `/sparql` en `/update` aanbiedt, met een bearer-token voor de tenant;
- een Linux- of macOS-host met een privémap op schijf voor de bytes van bestanden;
- Node.js 22 of nieuwer voor de worker en de operator-CLI;
- een reverse proxy die TLS afhandelt, bijvoorbeeld nginx;
- om vanaf broncode te bouwen: de Rust-toolchain uit `rust-toolchain.toml`, en pnpm voor de webclient.

> **Let op:** Voor het bouwen van de webclient vanaf broncode is nu nog een voorgebouwde checkout van de private designbibliotheek `@indentia/ui` naast de repository nodig. De bundel die eruit komt, heeft die afhankelijkheid niet.

## 1. De server bouwen en verpakken

```sh
cargo build --locked --release -p arsenal-indentiadb
sh registry/package-native.sh > arsenal-indentiadb.tar.gz
```

Het pakket bevat `bin/arsenal-indentiadb`, de scripts voor operator-CLI en worker onder `registry/`, de rapportqueries, een voorbeeldinventaris en de licentiebestanden. Zet `ARSENAL_NATIVE_BIN` als je binary niet in `target/release` staat. Het pakket is gebouwd voor het huidige platform.

Kopieer het archief naar de server, vergelijk de SHA-256 met die van het bouwmoment en pak het uit in een lege map.

## 2. De webclient bouwen

```sh
cd web
pnpm install --frozen-lockfile
pnpm bundle
shasum -a 256 -c arsenal-web.tar.gz.sha256
```

`arsenal-web.tar.gz` bevat alleen `index.html` en `assets/`. Pak het uit in de webroot van je reverse proxy.

## 3. De omgeving voorbereiden

Zet minstens deze variabelen voor de API, de worker en de CLI. Geef het token mee via je secretmanager; zet het nooit in een bestand in de repository.

```sh
export ARSENAL_TENANT=acme
export INDENTIADB_URL=https://indentiadb.example.org
export ARSENAL_BLOB_ROOT=/srv/arsenal/blobs
# INDENTIADB_TOKEN komt uit de secretmanager
```

Heb je een bestaande catalogus uit de legacy-backend geïmporteerd, zet dan ook `ARSENAL_CATALOG` op de gecontroleerde revisie. De volledige lijst staat bij [Configuratie](/docs/operations/configuration).

## 4. De eerste beheerder aanmaken

Genereer een willekeurige sleutel van minstens 32 bytes als base64url zonder opvulling en geef die alleen aan dit commando mee als `ARSENAL_ACCOUNT_KEY`:

```sh
node registry/cli.mjs account admin operator
```

Houd `ARSENAL_ACCOUNT_KEY` buiten de omgeving van de API en de worker. Meer accounts: [Accounts en rechten](/docs/administration/accounts-and-access).

## 5. De API en de worker starten

Draai ze als aparte, langlopende services, bijvoorbeeld met systemd:

```sh
./bin/arsenal-indentiadb
node registry/cli.mjs worker
```

De API meldt `Arsenal IndentiaDB listening on http://127.0.0.1:8080` en luistert alleen op loopback. De losse API stopt netjes bij SIGINT (Ctrl+C); stel je servicemanager zo in dat hij met SIGINT stopt. De worker maakt bij SIGINT of SIGTERM eerst de lopende taak af.

## 6. De reverse proxy ervoor zetten

Serveer de webclient en proxy de API-paden op één HTTPS-origin, en zet `AK_EXTERNAL_URL` op dat origin als je OIDC of modeluploads gebruikt. Volg [TLS en reverse proxy](/docs/operations/tls-and-reverse-proxy).

## 7. De installatie controleren

1. `curl -fsS http://127.0.0.1:8080/readyz` op de server geeft `200`.
2. Open de publieke URL, log in met `operator` en de sleutel, en kijk bij **Mijn toegang**: daar moet **Beheerder** staan.
3. Upload een klein bestand op **Artefacten** en controleer dat het verschijnt als `unscanned`.
4. Zet op **Taken** een integriteitscontrole in de wachtrij en controleer dat de worker hem afrondt.

## Andere manieren om te draaien

| Optie | Toelichting |
| --- | --- |
| Gecombineerd binary `arsenal` | Zet `ARSENAL_RUNTIME=indentiadb`. Dezelfde native service, dezelfde variabelen. |
| Containerimage `ghcr.io/indentiaplatform/arsenal-backend` | Bevat het gecombineerde binary `arsenal`. Zet `ARSENAL_RUNTIME=indentiadb`. Omdat de native service op loopback luistert, moet de reverse proxy de netwerknamespace van de container delen, bijvoorbeeld als sidecar in dezelfde pod. Het image bevat geen Node.js; draai de worker en de CLI dus elders. |
| API alleen in Node.js | `node registry/cli.mjs serve` uit de kleinere bundel van `sh registry/package.sh`. Alleen bearer-aanmelding, voor installaties zonder het Rust-binary. |

Gebruik de [Arsenal Helm-chart](https://github.com/IndentiaPlatform/arsenal/tree/main/charts/arsenal) om de native of de full-runtime op Kubernetes te draaien. De chart kan ook de repositories, groepen, rechten en replicatie vanuit de values aanmaken. Voor lokale evaluatie met Docker Compose zet je `ARSENAL_RUNTIME=indentiadb` en maak je de eerste native beheerder aan met de CLI.
