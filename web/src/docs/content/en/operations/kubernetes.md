---
title: Kubernetes and OpenShift
description: Choose a runtime profile and install Arsenal with Helm.
order: 2.5
---

# Kubernetes and OpenShift

Use the Arsenal Helm chart on Kubernetes 1.29 or later. The chart runs the API and web proxy in one pod. The native runtime also runs the registry worker there. On OpenShift or OKD, set `openshift: true`.

## Choose a profile

| Profile | When to use it |
| --- | --- |
| `indentiadb` | Native Arsenal registry and model workflows. |
| `full` | Compatibility APIs and package protocols exposed by the full runtime. |
| Embedded IndentiaDB Community Edition | Local evaluation on a cluster that enforces NetworkPolicies. Use an external IndentiaDB for production. |

## Install

1. Obtain the chart and matching backend, web and worker images from the same Arsenal revision. For an isolated cluster, stage the images, including IndentiaDB if you install it there, in a registry the cluster can reach.
2. Start from the chart’s example for your runtime. Set the database endpoint and tenant, storage, ingress and the image locations and tags.
3. Create the namespace and referenced Secrets through your deployment tooling. Follow the chart’s first-administrator setup for your profile.
4. Install the release from the root of the Arsenal checkout.

```sh
helm upgrade --install arsenal ./charts/arsenal \
  --namespace arsenal --create-namespace \
  --values ./arsenal-values.yaml --wait
```

Start with the [upstream Helm chart guide](https://github.com/IndentiaPlatform/arsenal/tree/main/charts/arsenal) for profile-specific values, provisioning and multi-node operation. See also [Air-gapped use](/docs/operations/air-gapped) and [Storage and backup](/docs/operations/storage-and-backup).
