import { check } from './indentiadb.mjs';

// Consume Arsenal's CycloneDX JSON export with VEX. The root is the
// image, never an extra package level. A flat inventory cannot prove depth.
export function fromBom(image) {
  const bom = image.bom;
  check(bom?.bomFormat === 'CycloneDX' && Array.isArray(bom.components), 'Expected CycloneDX JSON');
  check(!('direct' in image || 'components' in image), 'Provide one dependency source per image');
  const root = bom.metadata?.component;
  const rootId = root?.['bom-ref'];
  check(typeof rootId === 'string' && rootId, 'Missing CycloneDX root');
  for (const hash of root.hashes ?? []) {
    if (hash.alg === 'SHA-256')
      check('sha256:' + hash.content.toLowerCase() === image.digest, 'SBOM digest mismatch');
  }
  const components = new Map();
  for (const item of bom.components) {
    const ref = item['bom-ref'];
    check(ref && ref !== rootId && !components.has(ref), 'Duplicate or missing bom-ref');
    check(!item.components?.length, 'Flatten nested components and supply their dependency edges');
    components.set(ref, {
      ref,
      purl: item.purl,
      supplier: item.supplier?.name ?? 'Unknown',
      licenses: (item.licenses ?? []).map((l) => l.license?.id ?? l.license?.name ?? l.expression),
      findings: [],
      dependsOn: [],
    });
  }
  const dependencies = new Map();
  for (const { ref, dependsOn } of bom.dependencies ?? []) {
    check(!dependencies.has(ref) && (ref === rootId || components.has(ref)), 'Invalid dependency source');
    check(Array.isArray(dependsOn) && dependsOn.every((d) => components.has(d)), 'Invalid dependency target');
    dependencies.set(ref, dependsOn);
    if (ref !== rootId) components.get(ref).dependsOn = dependsOn;
  }
  check(!components.size || dependencies.has(rootId), 'Missing root dependency edges');
  const findings = [...image.findings];
  for (const issue of bom.vulnerabilities ?? []) {
    if (
      ['not_affected', 'false_positive', 'resolved', 'resolved_with_pedigree'].includes(issue.analysis?.state)
    )
      continue;
    check(issue.affects?.length, 'An open finding must identify affected components');
    for (const target of issue.affects) {
      check(!target.versions?.length, 'Resolve version ranges against installed components first');
      check(target.ref === rootId || components.has(target.ref), 'Unknown affected component');
      (target.ref === rootId ? findings : components.get(target.ref).findings).push(issue.id);
    }
  }
  return { ...image, findings, components: [...components.values()], direct: dependencies.get(rootId) ?? [] };
}
