---
title: TLS en reverse proxy
description: De HTTPS-voorkant op hetzelfde origin die Arsenal nodig heeft, met een nginx-voorbeeld en de headers, paden en limieten die ertoe doen.
order: 4
---

# TLS en reverse proxy

De native API spreekt gewoon HTTP en alleen op `127.0.0.1`. Hij handelt zelf nooit TLS af. Zet er een reverse proxy voor die:

- HTTPS afhandelt voor één publieke hostnaam;
- de statische webclient serveert en de API-paden doorstuurt naar de native API, op datzelfde origin;
- op dezelfde host of in dezelfde netwerknamespace draait als de API.

## Waarom hetzelfde origin belangrijk is

Browsersessies gebruiken de cookie `__Host-arsenal-session` (`Secure`, `HttpOnly`, `SameSite=Strict`, `Path=/`). Bij elk verzoek met een cookie controleert de server dat `Sec-Fetch-Site` same-origin is en dat `Origin`, als die er is, gelijk is aan `https://` plus de `Host`-header. Dus:

- serveer Arsenal via HTTPS;
- geef de oorspronkelijke `Host`-header ongewijzigd door aan de API;
- serveer webclient en API vanaf één hostnaam, op het rootpad. `__Host-`-cookies kun je niet tot een subpad beperken; gebruik dus per installatie een eigen hostnaam.

## Paden om door te sturen

| Padprefix | Gebruikt voor |
| --- | --- |
| `/api/` | API van de webclient, inloggen, OIDC-callback, taken, toeleveringsketen, containers, modellen |
| `/artifactory/` | Bestanden uploaden, downloaden, verwijderen, zoeken en de pingroute |
| `/v2/` | OCI-distributie voor containerclients |
| `/huggingface/` | Hugging Face-compatibele model-API en upload-URL's |
| `/health`, `/readyz` | Probes. Het voorbeeld hieronder stuurt ze niet door; probe ze in plaats daarvan op `127.0.0.1`. |

Al het andere is de webclient. Serveer bestaande bestanden uit `assets/` en val voor elk ander pad terug op `index.html`, zodat directe links zoals `/callback` en `/admin/jobs` werken.

## nginx-voorbeeld

De repository bevat `deploy/standalone/arsenal-web.conf`. Pas die zo aan voor de native runtime; certificaatpaden en hostnaam zijn voorbeelden.

```nginx
server {
    listen 443 ssl;
    server_name registry.example.org;
    ssl_certificate     /etc/nginx/tls/registry.crt;
    ssl_certificate_key /etc/nginx/tls/registry.key;

    root /usr/share/nginx/html;
    index index.html;
    add_header Referrer-Policy no-referrer always;
    add_header X-Content-Type-Options nosniff always;
    # De OIDC-callback-URL bevat een kortlevende code.
    access_log off;

    location ~ ^/(api|artifactory|v2|huggingface)(/|$) {
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_http_version 1.1;
        proxy_request_buffering off;
        proxy_buffering off;
        client_max_body_size 0;
        proxy_pass http://127.0.0.1:8080;
    }

    location /assets/ { try_files $uri =404; }
    location / { try_files $uri /index.html; }
}
```

Wijzig je `ARSENAL_PORT`, pas dan de upstream daarop aan.

## Logs en geheimen in URL's

- Log geen querystrings: de OIDC-callback `/callback?code=...` bevat een eenmalige code. Het voorbeeld zet het accesslog uit; houd je het aan, log dan het pad zonder query.
- Maskeer `/huggingface/*/arsenal-lfs/*` in accesslogs. Die URL's bevatten eenmalige uploadtickets.

## Verzoekgrootte en time-outs

De server dwingt zijn eigen limieten af; stel de proxy zo in dat hij die niet afknijpt.

| Upload | Limiet op de server |
| --- | --- |
| Generiek bestand via `PUT` | 1 GiB, met `Content-Length` en `X-Checksum-Sha256` |
| OCI-blobuploadsessie | 1 GiB, en het quotum van de organisatie |
| OCI-manifest | 4 MiB |
| Hugging Face-commitverzoek | 32 MiB; grote modelbestanden gaan via de aparte upload-URL's |

Grote overdrachten worden gestreamd; zet request buffering uit en sta lange overdrachten toe. Stel je eigen limieten voor het aantal verzoeken in op de proxy, want de native API heeft die niet.

## Uitgaande TLS

| Verbinding | Eis |
| --- | --- |
| IndentiaDB | `https://`, behalve `http://` op loopback. Verzoeken verlopen na 30 seconden. |
| OIDC-issuer | Alleen `https://`, voor discovery, autorisatie en token-endpoint. Extra CA's via `ARSENAL_OIDC_CA_FILE`. |
| SeaweedFS | `https://`, behalve `http://` op loopback. |
| Modelbronnen | `https://`, behalve `http://` op loopback. Redirects alleen naar origins uit `cdn`. |

De native server gebruikt voor deze verbindingen geen systeemproxy voor HTTP en volgt geen redirects naar IndentiaDB of de issuer.

## Legacy-compatibiliteitsbackend

De legacy-backend luistert op alle interfaces (`BIND_ADDRESS`, standaard `0.0.0.0:8080`) en heeft eigen opties voor TLS, CORS en de gateway. Voor de optionele aanmelding via de gateway zie `deploy/gate-sso/arsenal-web-front.nginx.conf` en de bijbehorende netwerkpolicy; die opzet geldt niet voor de IndentiaDB-runtime.
