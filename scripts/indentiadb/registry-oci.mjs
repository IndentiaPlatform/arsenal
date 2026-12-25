// Imported by registry-ha.mjs --oci. The caller owns an isolated local tenant.
import assert from 'node:assert/strict';
import { createHash, generateKeyPairSync, sign } from 'node:crypto';

export async function checkRegistry(node, request, token) {
  const digest = bytes => 'sha256:' + createHash('sha256').update(bytes).digest('hex');
  const repo = 'docker-hosted';
  const base = '/artifactory/api/repositories/' + repo;
  const image = '/v2/' + repo + '/team/proof';
  const media = 'application/vnd.oci.image.manifest.v1+json';
  const call = async (method, path, status, body, type = media) => {
    const headers = { authorization: 'Bearer ' + token, accept: media };
    if (body) headers['content-type'] = type;
    const reply = await fetch(node.origin + image + path, {
      method, body, headers, signal: AbortSignal.timeout(60000), redirect: 'error',
    });
    console.log(method, path, reply.status);
    assert.equal(reply.status, status, method + ' ' + path);
    return reply;
  };
  await request(node, '/api/v1/repositories', 'POST', {
    key: repo, name: 'Image proof', format: 'docker', repo_type: 'local', visibility: 'private',
  }, [200, 201]);
  await request(node, base + '/docker-routing', 'PUT', { usePath: true });
  assert.equal((await (await request(node, base)).json()).dockerPathEnabled, true);
  // Two all-zero blocks form an empty tar archive, distinct from an image
  // with no filesystem layers at all. Both have an OCI image config.
  const layer = Buffer.alloc(1024);
  const bytes = Buffer.from(JSON.stringify({
    architecture: 'amd64', os: 'linux', rootfs: { type: 'layers', diff_ids: [digest(layer)] },
  }));
  const config = {
    digest: digest(bytes), size: bytes.length, mediaType: 'application/vnd.oci.image.config.v1+json',
  };
  await call('POST', '/blobs/uploads/?digest=' + config.digest, 201, bytes, 'application/octet-stream');
  await call('POST', '/blobs/uploads/?digest=' + digest(layer), 201, layer, 'application/octet-stream');
  const manifest = { schemaVersion: 2, mediaType: media, config, layers: [
    { mediaType: 'application/vnd.oci.image.layer.v1.tar', digest: digest(layer), size: layer.length },
  ] };
  const scratch = Buffer.from(JSON.stringify({
    architecture: 'amd64', os: 'linux', rootfs: { type: 'layers', diff_ids: [] },
  }));
  await call('POST', '/blobs/uploads/?digest=' + digest(scratch), 201, scratch, 'application/octet-stream');
  const emptyPayload = JSON.stringify({
    ...manifest, layers: [], config: { ...config, digest: digest(scratch), size: scratch.length },
  });
  const emptyTag = '/manifests/release-empty';
  await call('PUT', emptyTag, 201, emptyPayload);
  const payload = JSON.stringify(manifest);
  const tag = '/manifests/release-1';
  await call('PUT', tag, 201, payload);
  const ref = '/manifests/' + digest(payload);
  for (const resource of [tag, ref]) {
    const head = await call('HEAD', resource, 200);
    assert.equal(head.headers.get('docker-content-digest'), digest(payload));
    assert.equal(await (await call('GET', resource, 200)).text(), payload);
  }
  const blob = await call('GET', '/blobs/' + config.digest, 200);
  assert.deepEqual(Buffer.from(await blob.arrayBuffer()), bytes);
  const harbor = '/api/v2.0/projects/' + repo + '/repositories/team%252Fproof/artifacts/release-1';
  assert.equal((await (await request(node, harbor)).json()).digest, digest(payload));
  const source = harbor.replace(/release-1$/, digest(payload));
  await request(node, source + '/tags', 'POST', { name: 'copy' }, [201]);
  await request(node, source + '/tags', 'POST', { name: 'copy' }, [409]);
  assert.equal(await (await call('GET', '/manifests/copy', 200)).text(), payload);
  await request(node, source + '/tags/copy', 'DELETE');
  await call('GET', '/manifests/copy', 404);
  assert.equal(await (await call('GET', tag, 200)).text(), payload);
  console.log('Passed Harbor create, conflict and delete with the original tag preserved.');

  // Exercise the same project-scoped service account lifecycle as the UI.
  const robots = '/api/v2.0/robots';
  const create = await request(node, robots, 'POST', {
    name: 'reader', level: 'project', duration: 1,
    permissions: [{ kind: 'project', namespace: repo, access: [{ resource: 'repository', action: 'pull' }] }],
  }, [201]);
  assert.equal(create.headers.get('cache-control'), 'no-store');
  const robot = await create.json();
  assert.ok(robot.secret && robot.name && Number.isInteger(robot.id));
  const robotPath = robots + '/' + robot.id;
  const detail = await (await request(node, robotPath)).json();
  assert.ok(!('secret' in detail));
  assert.equal(detail.permissions[0].namespace, repo);
  const asRobot = (resource) => fetch(node.origin + resource, {
    headers: { authorization: 'Basic ' + Buffer.from(robot.name + ':' + robot.secret).toString('base64') },
    signal: AbortSignal.timeout(60000), redirect: 'error',
  });
  const projects = () => asRobot('/api/v2.0/projects');
  const granted = await projects();
  assert.equal(granted.status, 200);
  assert.deepEqual((await granted.json()).map(project => project.name), [repo]);
  const downloaded = await asRobot(image + ref);
  assert.equal(downloaded.status, 200);
  assert.equal(await downloaded.text(), payload);
  const filesystem = await asRobot(image + '/blobs/' + digest(layer));
  assert.equal(filesystem.status, 200);
  assert.deepEqual(Buffer.from(await filesystem.arrayBuffer()), layer);
  await request(node, robotPath, 'DELETE');
  const revoked = await projects();
  assert.equal(revoked.status, 401);
  await revoked.body?.cancel();
  const disabled = await asRobot(image + ref);
  assert([401, 403].includes(disabled.status), 'revoked robot received HTTP ' + disabled.status);
  await disabled.body?.cancel();
  console.log('Passed project robot grant, OCI manifest and layer pull, and revocation.');

  const { publicKey, privateKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  await request(node, base + '/registry-policy', 'PUT', {
    immutableTags: ['release-*'], requireSignature: true,
    trustedPublicKeys: [publicKey.export({ type: 'spki', format: 'pem' })],
  });
  const saved = await (await request(node, base + '/registry-policy')).json();
  assert.equal(saved.requireSignature, true);
  assert.deepEqual(saved.immutableTags, ['release-*']);
  for (const resource of [tag, ref]) {
    for (const method of ['GET', 'HEAD', 'DELETE']) await call(method, resource, 403);
  }
  await call('PUT', tag, 403, JSON.stringify({ ...manifest, annotations: { version: '2' } }));
  await call('PUT', tag, 201, payload);
  // Publish real Cosign simple-signing evidence against the selected
  // digest. No private key leaves the test process or reaches the server.
  const proof = Buffer.from(JSON.stringify({ critical: {
    type: 'cosign container image signature',
    identity: { 'docker-reference': 'registry.example.org/docker-hosted/team/proof' },
    image: { 'docker-manifest-digest': digest(payload) },
  } }));
  const signature = sign('sha256', proof, privateKey).toString('base64');
  await call('POST', '/blobs/uploads/?digest=' + digest(proof), 201, proof, 'application/octet-stream');
  const attached = JSON.stringify({
    ...manifest,
    layers: [{
      mediaType: 'application/vnd.dev.cosign.simplesigning.v1+json',
      digest: digest(proof), size: proof.length,
      annotations: { 'dev.cosignproject.cosign/signature': signature },
    }],
  });
  const evidenceTag = '/manifests/' + digest(payload).replace(':', '-') + '.sig';
  await call('PUT', evidenceTag, 201, attached);
  await call('GET', evidenceTag, 200);
  assert.equal(await (await call('GET', tag, 200)).text(), payload);
  assert.equal((await call('HEAD', ref, 200)).headers.get('docker-content-digest'), digest(payload));
  for (const resource of [emptyTag, '/manifests/' + digest(emptyPayload)]) {
    for (const method of ['GET', 'HEAD', 'DELETE']) await call(method, resource, 403);
  }
  console.log('Passed OCI push/pull, Harbor digest, immutable release and unsigned pull policy.');
}
