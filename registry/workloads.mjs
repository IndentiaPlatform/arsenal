import { check } from './indentiadb.mjs';

// Convert only the status and identity fields needed for an impact report.
// Do not persist pod specs, environment variables, annotations or secret refs.
export function workloadInventory(input) {
  if (!('clusters' in input)) return input.workloads;
  check(!('workloads' in input) && Array.isArray(input.clusters), 'Specify workloads or clusters');
  const result = [];
  for (const { name, environment, pods } of input.clusters) {
    check(typeof name === 'string' && /^[a-z0-9][a-z0-9.-]*$/.test(name), 'Invalid cluster name');
    check(
      ['List', 'PodList'].includes(pods?.kind) && Array.isArray(pods.items) && !pods.metadata?.continue,
      'Expected a complete Kubernetes PodList',
    );
    for (const pod of pods.items) {
      check(pod.kind === 'Pod' && pod.metadata?.namespace && pod.metadata?.name, 'Invalid pod identity');
      const labels = pod.metadata.labels ?? {};
      const application =
        labels['app.kubernetes.io/part-of'] ?? labels['app.kubernetes.io/name'] ?? labels.app;
      for (const group of ['containerStatuses', 'initContainerStatuses', 'ephemeralContainerStatuses']) {
        for (const container of pod.status?.[group] ?? []) {
          if (!container.state?.running) continue;
          const digest = /(?:^|@|:\/\/)(sha256:[a-f0-9]{64})$/.exec(container.imageID ?? '');
          check(
            digest && application && container.name,
            'Running container lacks digest or application label',
          );
          result.push({
            id: [name, pod.metadata.namespace, pod.metadata.name, container.name].join('/'),
            application,
            environment,
            digest: digest[1],
            running: true,
          });
        }
      }
    }
  }
  return result;
}
