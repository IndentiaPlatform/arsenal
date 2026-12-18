---
title: TLS and reverse proxy
description: The same-origin HTTPS front that Arsenal needs, with an nginx example and the headers, paths and limits that matter.
order: 4
---

# TLS and reverse proxy

The native API speaks plain HTTP on `127.0.0.1` only. It never terminates TLS itself. Put a reverse proxy in front that:

- terminates HTTPS for one public hostname;
- serves the static web client and forwards the API paths to the native API, on that same origin;
- runs on the same host or in the same network namespace as the API.

## Why the same origin matters

Browser sessions use the cookie `__Host-arsenal-session` (`Secure`, `HttpOnly`, `SameSite=Strict`, `Path=/`). For every cookie-based request the server checks that `Sec-Fetch-Site` is same-origin and that `Origin`, when present, equals `https://` plus the `Host` header. So:

- serve Arsenal over HTTPS;
- pass the original `Host` header to the API unchanged;
- serve web client and API from one hostname, at the root path. `__Host-` cookies cannot be scoped to a sub-path, so use a dedicated hostname per installation.

## Paths to forward

| Path prefix | Used for |
| --- | --- |
| `/api/` | Web client API, sign-in, OIDC callback, jobs, supply chain, containers, models |
| `/artifactory/` | File upload, download, delete, search and the ping route |
| `/v2/` | OCI distribution for container clients |
| `/huggingface/` | Hugging Face-compatible model API and upload URLs |
| `/health`, `/readyz` | Probes. The example below does not forward them; probe them on `127.0.0.1` instead. |

Everything else is the web client. Serve existing files from `assets/` and fall back to `index.html` for every other path, so deep links such as `/callback` and `/admin/jobs` work.

## nginx example

The repository ships `deploy/standalone/arsenal-web.conf`. Adapt it like this for the native runtime; the certificate paths and hostname are placeholders.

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
    # The OIDC callback URL carries a short-lived code.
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

If you change `ARSENAL_PORT`, change the upstream to match.

## Logs and secrets in URLs

- Do not log query strings: the OIDC callback `/callback?code=...` carries a one-time code. The sample turns the access log off; if you keep it, log the path without the query.
- Redact `/huggingface/*/arsenal-lfs/*` in access logs. Those URLs carry one-time upload tickets.

## Request size and timeouts

The server enforces its own limits; set the proxy so it does not cut them short.

| Upload | Server limit |
| --- | --- |
| Generic file `PUT` | 1 GiB, with `Content-Length` and `X-Checksum-Sha256` |
| OCI blob upload session | 1 GiB, and the organization quota |
| OCI manifest | 4 MiB |
| Hugging Face commit request | 32 MiB; large model files go through the separate upload URLs |

Large transfers stream; disable request buffering and allow long transfers. Apply your own request-rate limits at the proxy, because the native API has none.

## Outbound TLS

| Connection | Requirement |
| --- | --- |
| IndentiaDB | `https://`, except `http://` on loopback. Requests time out after 30 seconds. |
| OIDC issuer | `https://` only, for discovery, authorization and token endpoints. Extra CAs through `ARSENAL_OIDC_CA_FILE`. |
| SeaweedFS | `https://`, except `http://` on loopback. |
| Model sources | `https://`, except `http://` on loopback. Redirects only to origins listed in `cdn`. |

The native server does not use a system HTTP proxy for these connections and does not follow redirects to IndentiaDB or the issuer.

## Legacy compatibility backend

The legacy backend listens on all interfaces (`BIND_ADDRESS`, default `0.0.0.0:8080`) and has its own TLS, CORS and gateway options. For the optional gateway sign-in see `deploy/gate-sso/arsenal-web-front.nginx.conf` and its network policy; that setup does not apply to the IndentiaDB runtime.
