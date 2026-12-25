#!/usr/bin/env bash
# Lightweight OKD/Kubernetes collector for Arsenal Runtime Security.
# Reads running container image refs + digests from the cluster and posts a
# snapshot to POST /api/v1/runtime/clusters/<CLUSTER_ID>/snapshots.
#
# Required env:
#   ARSENAL_URL         e.g. https://arsenal.example.org
#   ARSENAL_TOKEN       Bearer token (or ARSENAL_USER + ARSENAL_PASS)
#   CLUSTER_ID          UUID returned by POST /api/v1/runtime/clusters
#   KUBE_CONTEXT        explicit oc context
# Optional env:
#   NAMESPACE           restrict to one namespace (default: all namespaces)
set -euo pipefail

: "${ARSENAL_URL:?Set ARSENAL_URL}"
: "${CLUSTER_ID:?Set CLUSTER_ID}"

: "${KUBE_CONTEXT:?Set KUBE_CONTEXT}"

NS_ARGS=(-A)
if [ -n "${NAMESPACE:-}" ]; then
  NS_ARGS=(-n "$NAMESPACE")
fi

PAYLOAD=$(oc --context "$KUBE_CONTEXT" get pods "${NS_ARGS[@]}" --field-selector=status.phase=Running -o json | jq '{
  agent_version: "arsenal-collector/0.1",
  workloads: [
    .items[] as $p
    | ($p.status.containerStatuses // [])[]
    | {
        namespace: $p.metadata.namespace,
        workload_kind: (($p.metadata.ownerReferences[0].kind) // "Pod"),
        workload_name: (($p.metadata.ownerReferences[0].name) // $p.metadata.name),
        pod_name: $p.metadata.name,
        container_name: .name,
        image_ref: .image,
        image_digest: (.imageID // ""),
        running_since: (.state.running.startedAt // null)
      }
  ]
}')

AUTH_ARGS=()
if [ -n "${ARSENAL_TOKEN:-}" ]; then
  AUTH_ARGS+=(-H "Authorization: Bearer ${ARSENAL_TOKEN}")
elif [ -n "${ARSENAL_USER:-}" ] && [ -n "${ARSENAL_PASS:-}" ]; then
  AUTH_ARGS+=(-u "${ARSENAL_USER}:${ARSENAL_PASS}")
else
  echo "Set ARSENAL_TOKEN or ARSENAL_USER/ARSENAL_PASS" >&2
  exit 1
fi

curl -fsS -X POST "${AUTH_ARGS[@]}" \
  -H "Content-Type: application/json" \
  -d "$PAYLOAD" \
  "${ARSENAL_URL%/}/api/v1/runtime/clusters/${CLUSTER_ID}/snapshots"
echo
