import { createServer } from 'node:http';
import { createReadStream } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { pipeline } from 'node:stream/promises';
import { join } from 'node:path';
import { authenticate, permits, read } from './state.mjs';
import { enqueue, validTask, validReport } from './jobs.mjs';
import { report } from './graph.mjs';
import { blob, verifiedCopy, validPath } from './catalog.mjs';
import { resolve, visible, search, upload, decide, validRepository } from './objects.mjs';
import { check } from './indentiadb.mjs';

function reply(res, status, data) {
  res.writeHead(status, { 'content-type': 'application/json' });
  res.end(JSON.stringify(data ?? { status }));
}

async function parseBody(req) {
  const chunks = [];
  let total = 0;
  for await (const chunk of req) {
    total += chunk.length;
    if (total > 8192) return null;
    chunks.push(chunk);
  }
  try {
    return JSON.parse(Buffer.concat(chunks).toString('utf8'));
  } catch {
    return null;
  }
}

async function handle(ctx, req, res) {
  res.setHeader('Cache-Control', 'private, no-store');
  res.setHeader('X-Content-Type-Options', 'nosniff');
  const login = () => authenticate(ctx.db, req.headers.authorization);
  const identity = await login();
  if (!identity) {
    res.setHeader('WWW-Authenticate', 'Bearer');
    return reply(res, 401);
  }
  const { method } = req;
  const [raw, query] = req.url.split('?');
  const params = new URLSearchParams(query);
  if (method === 'GET' && raw === '/api/v1/me') return reply(res, 200, identity);
  if (raw === '/api/v1/jobs' && method === 'POST') {
    if (!identity.admin) return reply(res, 403);
    const task = await parseBody(req);
    if (!validTask(task)) return reply(res, 400);
    return reply(res, 202, { id: await enqueue(ctx.db, task) });
  }
  const job = /^\/api\/v1\/jobs\/([a-f0-9-]{36})$/.exec(raw);
  if (job && method === 'GET') {
    if (!identity.admin) return reply(res, 403);
    const current = await read(ctx.db, 'jobs', job[1]);
    return current ? reply(res, 200, current.data) : reply(res, 404);
  }
  const pathReport = /^\/api\/v1\/supply-chain\/([a-f0-9]{64})\/([a-z]+)$/.exec(raw);
  if (pathReport && method === 'GET') {
    if (!identity.admin) return reply(res, 403);
    const [, revision, kind] = pathReport;
    const issue = params.get('issue') ?? undefined;
    if (
      [...params.keys()].some((k) => k !== 'issue') ||
      params.getAll('issue').length > 1 ||
      !validReport(kind, revision, issue)
    )
      return reply(res, 400);
    return reply(res, 200, await report(ctx.db, revision, kind, issue));
  }
  if (raw === '/api/v1/search/quick' && method === 'GET') {
    const repo = params.get('repository'),
      term = params.get('q');
    if (!validRepository(repo) || !validPath(term)) return reply(res, 400);
    if (!permits(identity, repo, 'read')) return reply(res, 403);
    return reply(res, 200, { items: await search(ctx, repo, term) });
  }
  const artifact = /^\/artifactory\/([^/]+)\/(.+)$/.exec(raw);
  if (!artifact) return reply(res, 404);
  let repository, path;
  try {
    repository = decodeURIComponent(artifact[1]);
    path = decodeURIComponent(artifact[2]);
  } catch {
    return reply(res, 400);
  }
  if (!validRepository(repository) || !validPath(path)) return reply(res, 400);
  const action = new Map([
    ['HEAD', 'read'],
    ['GET', 'read'],
    ['PUT', 'write'],
    ['DELETE', 'delete'],
  ]).get(method);
  if (!action) return reply(res, 405);
  const allowed = (who) => who && permits(who, repository, action);
  if (!allowed(identity)) return reply(res, 403);
  const digest = req.headers['x-checksum-sha256'];
  if (method === 'PUT' || method === 'DELETE') {
    if (typeof digest !== 'string' || !/^[0-9a-f]{64}$/.test(digest)) return reply(res, 400);
    if (method === 'DELETE') {
      const row = await decide(ctx, repository, path, digest, 'deleted');
      return row ? reply(res, 200, row) : reply(res, 409);
    }
    const size = Number(req.headers['content-length']);
    if (!Number.isSafeInteger(size) || size < 0) return reply(res, 411);
    if (size > ctx.maxBytes) return reply(res, 413);
    const row = await upload(ctx, repository, path, req, digest, size, async () => allowed(await login()));
    return row ? reply(res, 201, row) : reply(res, 409);
  }
  const { row } = await resolve(ctx, repository, path);
  if (!visible(row)) return reply(res, 404);
  const headers = {
    'content-type': 'application/octet-stream',
    'content-disposition': 'attachment',
    'content-length': row.size,
    'x-checksum-sha256': row.sha256,
    etag: '"' + row.sha256 + '"',
  };
  if (method === 'HEAD') return res.writeHead(200, headers).end();
  const temp = await mkdtemp(join(ctx.storage, '.read-'));
  try {
    const file = join(temp, 'payload');
    await verifiedCopy(blob(ctx.storage, ctx.db.tenant, row.sha256), file, row.sha256, row.size, false);
    if (!allowed(await login())) return reply(res, 403);
    const latest = await resolve(ctx, repository, path);
    if (!visible(latest.row) || latest.row.sha256 !== row.sha256) return reply(res, 404);
    res.writeHead(200, headers);
    await pipeline(createReadStream(file), res);
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
}

export function server({ db, storage, catalog, maxBytes = 1024 ** 3 }) {
  check(storage && (!catalog || /^[a-f0-9]{64}$/.test(catalog)), 'Invalid registry configuration');
  return createServer({ requestTimeout: 120000 }, (req, res) => {
    handle({ db, storage, catalog, maxBytes }, req, res).catch((error) => {
      if (res.headersSent) return res.destroy();
      if (error.message === 'Artifact checksum or size mismatch') return reply(res, 422);
      if (error.message === 'Snapshot not published for this tenant') return reply(res, 404);
      if (error.message.includes('narrow your query') || error.message === 'Narrow the search')
        return reply(res, 422);
      // Do not surface filesystem locations, backend responses or credentials.
      reply(res, 503);
    });
  });
}
