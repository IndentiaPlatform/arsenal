import { createHash } from 'node:crypto';
import { createServer } from 'node:http';
import { sha } from '../indentiadb.mjs';

const git = (data) =>
  createHash('sha1')
    .update('blob ' + data.length + '\0')
    .update(data)
    .digest('hex');
const model = 'test-user/tiny';
const tensor = Buffer.from('{"weight":{"dtype":"F32","shape":[2],"data_offsets":[0,8]}}');
const weights = Buffer.concat([Buffer.alloc(8), tensor, Buffer.alloc(8)]);
weights.writeBigUInt64LE(BigInt(tensor.length));
const commit = 'a'.repeat(40);

export async function modelSource(token) {
  const paths = new Map([
    ['config.json', Buffer.from('{"model_type":"mini"}')],
    ['docs/README.md', Buffer.from('# Demo')],
    ['weights.safetensors', weights],
  ]);
  let fault = '';
  const server = createServer((req, res) => {
    const path = new URL(req.url, 'http://localhost').pathname;
    if (req.headers.authorization !== 'Bearer ' + token) {
      res.writeHead(401).end();
      return;
    }
    if (path.endsWith('/revision/main')) {
      res.end(
        JSON.stringify({
          id: model,
          sha: commit,
          siblings: [...paths.keys()].map((rfilename) => ({ rfilename })),
        }),
      );
      return;
    }
    if (path.endsWith('/tree/' + commit)) {
      const rows = [...paths].map(([path, data]) => ({
        path,
        type: 'file',
        oid: git(data),
        size: data.length,
        ...(path.startsWith('weights') ? { lfs: { size: data.length, oid: sha(data), pointerSize: 124 } } : {}),
      }));
      if (fault === 'missing') rows.pop();
      if (fault === 'duplicate') rows.push(rows[0]);
      res.end(JSON.stringify(rows));
      return;
    }
    const key = path.split('/resolve/' + commit + '/')[1];
    if (!paths.has(key)) {
      res.writeHead(404).end();
      return;
    }
    if (fault === 'redirect') {
      res.writeHead(307, { Location: 'http://127.0.0.1:1/leak' }).end();
      return;
    }
    if (fault === 'pause') {
      setTimeout(() => res.end(), 500);
      return;
    }
    res.setHeader('X-Repo-Commit', fault === 'moved' ? 'b'.repeat(40) : commit);
    res.end(fault === 'bad-lfs' && key.startsWith('weights') ? Buffer.alloc(weights.length) : paths.get(key));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));

  return {
    server,
    url: 'http://127.0.0.1:' + server.address().port,
    fail(mode) {
      fault = mode;
    },
  };
}
