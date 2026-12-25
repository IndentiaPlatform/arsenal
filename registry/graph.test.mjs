import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import { IndentiaDB, sha } from './indentiadb.mjs';
import { triples, publish, report } from './graph.mjs';

const fixture = JSON.parse(await readFile(new URL('example.json', import.meta.url), 'utf8'));
const cve = 'CVE-2021-44228';

test('reject broken links and unscoped writes before issuing updates', () => {
  for (const change of [
    (s) => s.images[0].components[0].dependsOn.push('absent'),
    (s) => s.images[2].bases.push(s.images[0].digest),
    (s) => s.images.push(s.images[0]),
    (s) => (s.workloads[0].digest = 'latest'),
    (s) => (s.images[0].direct = []),
    (s) => (s.workloads[0].running = 'false'),
  ]) {
    const copy = structuredClone(fixture);
    change(copy);
    assert.throws(() => triples('shop', copy));
  }
  assert.throws(() => triples('shop/>', fixture));
  assert.throws(() => new IndentiaDB({ ARSENAL_TENANT: 'shop', INDENTIADB_URL: 'http://example.org' }));
});

function withBom() {
  const input = structuredClone(fixture);
  const image = input.images[2];
  delete image.direct;
  delete image.components;
  image.bom = {
    bomFormat: 'CycloneDX',
    metadata: {
      component: { 'bom-ref': 'root', hashes: [{ alg: 'SHA-256', content: image.digest.slice(7) }] },
    },
    components: [{ 'bom-ref': 'base-lib', purl: 'pkg:generic/example/base@1' }],
    dependencies: [{ ref: 'root', dependsOn: ['base-lib'] }],
    vulnerabilities: ['in_triage', 'not_affected', 'resolved'].map((state) => ({
      id: state,
      analysis: { state },
      affects: [{ ref: 'base-lib' }],
    })),
  };
  return input;
}

test('CycloneDX matches by digest, preserves findings under review and excludes cleared issues', () => {
  const input = withBom();
  const rows = triples('shop', input).join('\n');
  assert.match(rows, /in_triage/);
  assert.doesNotMatch(rows, /not_affected|resolved/);
  input.images[2].bom.metadata.component.hashes[0].content = 'a'.repeat(64);
  assert.throws(() => triples('shop', input), /digest mismatch/);
});

test('partial readback never publishes a snapshot', async () => {
  const writes = [];
  const db = {
    ns: 'https://id.indentia.ai/sources/shop/arsenal/',
    tenant: 'shop',
    update: async (text) => writes.push(text),
    select: async () => [],
  };
  await assert.rejects(publish(db, fixture), /readback/);
  assert.equal(writes.length, 1);
  assert.doesNotMatch(writes[0], /a:revision/);
});

if (process.env.ARSENAL_TEST_DB) {
  test('real IndentiaDB: reports use only the selected tenant and verified revision', async () => {
    const endpoint = process.env.ARSENAL_TEST_DB;
    assert.equal(new URL(endpoint).hostname, '127.0.0.1');
    const connect = () =>
      new IndentiaDB({ INDENTIADB_URL: endpoint, ARSENAL_TENANT: 'test-' + randomUUID() });
    const db = connect();
    const { revision } = await publish(db, fixture);
    assert.equal((await publish(db, fixture)).revision, revision);
    const query = async (kind, issue) => (await report(db, revision, kind, issue)).rows;
    assert.deepEqual(
      (await query('applications', cve)).map((r) => r.application),
      ['Checkout'],
    );
    assert.deepEqual(await query('applications', 'missing" ) } #'), []);
    assert.deepEqual(
      (await query('licenses')).map((r) => r.license),
      ['GPL-3.0-only'],
    );
    assert.deepEqual(
      (await query('rejected')).map((r) => r.workload).sort(),
      fixture.workloads
        .slice(0, 2)
        .map((w) => w.id)
        .sort(),
    );
    assert.deepEqual((await query('rebuilds', 'DEMO-BASE')).map((r) => r.build).sort(), [
      'checkout/42',
      'runtime/8',
    ]);
    assert.deepEqual(
      (await query('suppliers')).map((r) => [r.supplier, r.risks]),
      [
        ['Example', 2],
        ['Apache', 1],
      ],
    );
    await assert.rejects(report(connect(), revision, 'rejected'), /not published/);
    const changed = withBom();
    changed.images[0].status = 'approved';
    changed.images[0].components[2].dependsOn.push('web');
    changed.images[0].components[0].licenses.push('GPL-3.0-only');
    const next = await publish(db, changed);
    assert.equal((await report(db, next.revision, 'rejected')).rows.length, 0);
    assert.equal((await report(db, next.revision, 'licenses')).rows.length, 1);
    assert.equal((await report(db, next.revision, 'rebuilds', 'in_triage')).rows.length, 2);
    assert.equal((await query('rejected')).length, 2);
  });
}

test('Kubernetes inventory uses immutable observed IDs, excludes stopped containers and never stores pod secrets', () => {
  const snapshot = structuredClone(fixture);
  delete snapshot.workloads;
  const container = {
    name: 'web',
    state: { running: {} },
    imageID: 'docker-pullable://example/checkout@' + snapshot.images[0].digest,
  };
  const pod = {
    kind: 'Pod',
    metadata: { namespace: 'shop', name: 'checkout-1', labels: { app: 'Shop' } },
    spec: { env: [{ name: 'ignored', value: 'private-value' }] },
    status: { containerStatuses: [container, { name: 'previous', state: { terminated: {} } }] },
  };
  snapshot.clusters = [{ name: 'east', environment: 'production', pods: { kind: 'PodList', items: [pod] } }];
  const rows = triples('shop', snapshot).join('\n');
  assert.match(rows, /east\/shop\/checkout-1\/web/);
  assert.doesNotMatch(rows, /private-value|previous/);
  container.imageID = 'checkout:latest';
  assert.throws(() => triples('shop', snapshot), /lacks digest/);
});

if (process.env.ARSENAL_TEST_AUTH_DB) {
  test('authenticated IndentiaDB: service tokens enforce tenant and write boundaries', async () => {
    const url = process.env.ARSENAL_TEST_AUTH_DB;
    assert.equal(new URL(url).hostname, '127.0.0.1');
    const connect = (token) =>
      new IndentiaDB({
        INDENTIADB_URL: url,
        ARSENAL_TENANT: process.env.ARSENAL_TENANT,
        INDENTIADB_TOKEN: token,
      });
    const {
      ARSENAL_TEST_WRITER: writer,
      ARSENAL_TEST_READER: reader,
      ARSENAL_TEST_OTHER: other,
      ARSENAL_TEST_OTHER_TENANT: otherTenant,
    } = process.env;
    assert.ok(writer && reader && other && otherTenant && otherTenant !== process.env.ARSENAL_TENANT);
    const db = connect(writer);
    const { revision } = await publish(db, fixture);
    const result = await report(connect(reader), revision, 'applications', cve);
    assert.deepEqual(
      result.rows.map((row) => row.application),
      ['Checkout'],
    );
    // Prove the second token is valid on its own tenant first.
    const foreign = new IndentiaDB({
      INDENTIADB_URL: url,
      ARSENAL_TENANT: otherTenant,
      INDENTIADB_TOKEN: other,
    });
    await publish(foreign, fixture);
    for (const outsider of [connect(), connect(other)]) {
      await assert.rejects(report(outsider, revision, 'applications', cve), /not published|HTTP 40[13]/);
    }
    const changed = structuredClone(fixture);
    changed.images[0].status = 'approved';
    for (const outsider of [connect(), connect(reader), connect(other)]) {
      await assert.rejects(publish(outsider, changed), /HTTP 40[13]|did not confirm|readback/);
    }
    const candidate = triples(db.tenant, changed);
    const foreignRevision = sha(candidate.join('\n'));
    const rows = await db.select(
      'SELECT ?s WHERE { GRAPH <' + db.ns + 'graph/' + foreignRevision + '> { ?s ?p ?o } } LIMIT 1',
    );
    assert.deepEqual(rows, []);
  });
}
