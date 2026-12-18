---
title: Bedrijfsvoering
description: Hoe je een Arsenal-instantie installeert, configureert, beveiligt, back-upt en bijwerkt.
order: 0
---

# Bedrijfsvoering

Deze sectie is voor wie Arsenal installeert en draaiende houdt. Ze beschrijft de **IndentiaDB-runtime**, de huidige Arsenal-server. Waar de oudere legacy-compatibiliteitsbackend (PostgreSQL) afwijkt, staat dat erbij.

## Wat je draait

Een Arsenal-installatie op IndentiaDB bestaat uit vier delen:

| Onderdeel | Wat het doet |
| --- | --- |
| Webclient | Een statische single-page-applicatie (`index.html` plus `assets/`), geserveerd door je webserver. |
| Native API | Het Rust-binary `arsenal-indentiadb`. Het bedient de webclient, bestandsoverdracht, het OCI-register onder `/v2/` en de Hugging Face-compatibele model-API. |
| Worker | `node registry/cli.mjs worker`. Voert taken uit de wachtrij uit: integriteitscontroles, inventarissen publiceren, rapporten en geïmporteerde scans. |
| IndentiaDB | Bewaart accounts, rechten, sessies, taken, metadata van bestanden en containers en de grafen van de toeleveringsketen, via SPARQL. |

De bytes van bestanden staan in een privémap op schijf. Modelbestanden kunnen ook in SeaweedFS staan. PostgreSQL en OpenSearch worden niet gebruikt.

## Pagina's in deze sectie

- [Architectuur](/docs/operations/architecture): wat waar draait en hoe verzoeken lopen.
- [Installatie](/docs/operations/installation): Arsenal bouwen, verpakken en starten.
- [Configuratie](/docs/operations/configuration): elke omgevingsvariabele met de standaardwaarde.
- [TLS en reverse proxy](/docs/operations/tls-and-reverse-proxy): de HTTPS-voorkant op hetzelfde origin die Arsenal nodig heeft.
- [OIDC inrichten](/docs/operations/oidc-setup): ZITADEL, Keycloak of een andere issuer koppelen.
- [Opslag en back-up](/docs/operations/storage-and-backup): waar data staat en hoe je die back-upt en terugzet.
- [Upgrades en migratie](/docs/operations/upgrades): de runtime bijwerken en overstappen vanaf de legacy-backend.
- [Zonder internet](/docs/operations/air-gapped): draaien zonder internettoegang.
- [Health checks en logs](/docs/operations/health-and-logs): probes en waar je logs vindt.
- [Lokale ontwikkeling en tests](/docs/operations/development-and-testing): de lokale testomgeving en de testniveaus.
