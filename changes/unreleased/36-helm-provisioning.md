---
section: Added
issues: [#36]
---
- **The Helm chart can configure the instance it installs** (#36). With `provisioning.enabled=true` a post-install and post-upgrade Job creates and updates repositories, docker connectors, groups, permissions, peers, sync policies and lifecycle policies from the chart values, with credentials read from Kubernetes Secrets. It never deletes, and `provisioning.dryRun` only logs. `dockerConnectors` adds the docker ports to the Service, and `openshift: true` leaves the UID, GID and fsGroup to the cluster.
