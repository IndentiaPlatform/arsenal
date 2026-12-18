// Run during the export freeze with a source reader in the same access
// policy as the intended audience. Never infer "clean" from a SQL NULL.
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { createInterface } from 'node:readline';
import { check } from './indentiadb.mjs';
import { validRepository } from './objects.mjs';
import { validPath } from './catalog.mjs';

async function verify(row, origin, token) {
  check(validRepository(row.repository) && validPath(row.path), 'Invalid coordinates');
  const path = [row.repository, ...row.path.split('/')].map(encodeURIComponent).join('/');
  const res = await fetch(origin + '/artifactory/' + path, {
    headers: { authorization: 'Bearer ' + token, 'accept-encoding': 'identity' },
    signal: AbortSignal.timeout(120000),
    redirect: 'error',
  });
  if ([403, 404].includes(res.status)) {
    await res.body?.cancel();
    return false;
  }
  check(res.status === 200, 'Source read failed: HTTP ' + res.status);
  const digest = createHash('sha256');
  let size = 0;
  for await (const chunk of res.body) {
    size += chunk.length;
    check(size <= row.size, 'Source file too large');
    digest.update(chunk);
  }
  check(size === row.size && digest.digest('hex') === row.sha256, 'Source digest mismatch');
  return true;
}

async function main() {
  const { ARSENAL_SOURCE_TOKEN: token, ARSENAL_SOURCE_URL: source } = process.env;
  const url = new URL(source);
  check(
    url.pathname === '/' &&
      !url.search &&
      !url.hash &&
      !url.username &&
      !url.password &&
      (url.protocol === 'https:' ||
        (url.protocol === 'http:' && ['127.0.0.1', '[::1]'].includes(url.hostname))),
    'Expected a trusted HTTPS source origin or loopback',
  );
  check(token && process.argv.length === 3, 'Expected source token and export file');
  const lines = createInterface({ input: createReadStream(process.argv[2]), crlfDelay: Infinity });
  for await (const line of lines) {
    const row = JSON.parse(line);
    if (row.quarantine === 'unknown' && row.sourceUnheld === true && (await verify(row, url.origin, token))) {
      row.quarantine = 'not_quarantined';
      row.verifiedDownload = row.sha256;
    }
    console.log(JSON.stringify(row));
  }
}
main().catch((e) => {
  console.error(e.message);
  process.exitCode = 1;
});
