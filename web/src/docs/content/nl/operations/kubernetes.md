---
title: Kubernetes en OpenShift
description: Kies een runtimeprofiel en installeer Arsenal met Helm.
order: 2.5
---

# Kubernetes en OpenShift

Gebruik de Arsenal Helm-chart op Kubernetes 1.29 of nieuwer. De chart draait de API en webproxy in één pod. De native runtime draait daarin ook de registry-worker. Zet op OpenShift of OKD `openshift: true`.

## Kies een profiel

| Profiel | Waarvoor |
| --- | --- |
| `indentiadb` | Native Arsenal-register en modelworkflows. |
| `full` | Compatibiliteits-API’s en packageprotocollen van de volledige runtime. |
| Ingebouwde IndentiaDB Community Edition | Lokale evaluatie op een cluster dat NetworkPolicies afdwingt. Gebruik voor productie een externe IndentiaDB. |

## Installeer Arsenal

1. Haal de chart en bijbehorende backend-, web- en workerimages op van dezelfde Arsenal-revisie. Zet voor een geïsoleerd cluster de images klaar in een register dat het cluster kan bereiken. Zet ook het IndentiaDB-image klaar als je de database daar installeert.
2. Begin met het voorbeeld voor je runtime. Configureer het database-endpoint, de tenant, opslag, ingress en de locaties en tags van de images.
3. Maak de namespace en de vereiste Secrets aan via je deploymenttooling. Volg voor het eerste beheerdersaccount de instructies voor je profiel.
4. Installeer de Helm-release vanuit de hoofdmap van de Arsenal-checkout.

```sh
helm upgrade --install arsenal ./charts/arsenal \
  --namespace arsenal --create-namespace \
  --values ./arsenal-values.yaml --wait
```

De [Helm-chartgids in de bronrepository](https://github.com/IndentiaPlatform/arsenal/tree/main/charts/arsenal) beschrijft de instellingen per profiel, provisioning en draaien op meerdere nodes. Zie ook [Air-gapped gebruik](/docs/operations/air-gapped) en [Opslag en back-up](/docs/operations/storage-and-backup).
