import { migrate } from './catalog.mjs';
import { readFile, mkdir } from 'node:fs/promises';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { IndentiaDB, check } from './indentiadb.mjs';
import { publish, report } from './graph.mjs';
import { stageAccounts } from './accounts.mjs';
import { stageScans, stageHistory } from './scans.mjs';
import { work } from './jobs.mjs';
import { account, read } from './state.mjs';
import { search } from './search.mjs';
import { decide, retrieve } from './objects.mjs';
import { server } from './server.mjs';

async function main([command, key, kind, issue, ...rest]) {
  const db = new IndentiaDB();
  const storage = process.env.ARSENAL_BLOB_ROOT;
  const catalog = process.env.ARSENAL_CATALOG;
  if (command === 'serve' && !key) {
    const port = Number(process.env.ARSENAL_PORT ?? 8080);
    check(storage, 'Specify ARSENAL_BLOB_ROOT');
    await mkdir(storage, { recursive: true, mode: 0o700 });
    const http = server({ db, storage, catalog });
    http.listen(port, '127.0.0.1');
    await once(http, 'listening');
    console.error('Arsenal listening on http://127.0.0.1:' + http.address().port);
    return;
  }
  if (command === 'worker' && !key) {
    let stopping = false;
    for (const signal of ['SIGINT', 'SIGTERM'])
      process.once(signal, () => {
        stopping = true;
      });
    while (!stopping) {
      try {
        if (await work(db, { storage, catalog })) continue;
      } catch {
        console.error('IndentiaDB job processing unavailable, retrying');
      }
      await delay(2000);
    }
    return;
  }
  if (command === 'work' && !key) return work(db, { storage, catalog });
  if (command === 'stage-history' && key && !kind) return stageHistory(db, key);
  if (command === 'stage-scans' && key && !kind) return stageScans({ db, catalog }, key);
  if (command === 'stage-accounts' && key && !kind) return stageAccounts(db, key);
  if (command === 'account' && kind && !rest.length) {
    if (key === 'show' && !issue) {
      const current = await read(db, 'accounts', kind);
      check(current, 'Unknown account');
      const { active, admin, grants, sourceId, wasActive, wasAdmin, sources } = current.data;
      return { name: kind, active, admin, grants, sourceId, wasActive, wasAdmin, sources };
    }
    check(
      ['admin', 'create', 'rotate', 'disable', 'permissions', 'restore-admin', 'revoke-group'].includes(key),
      'Unknown account command',
    );
    check(
      ['permissions', 'revoke-group'].includes(key) ? !!issue : !issue,
      'Invalid account command arguments',
    );
    const change = { action: key };
    if (key === 'revoke-group') change.groupId = issue;
    else if (issue) change.grants = JSON.parse(await readFile(issue, 'utf8'));
    return account(db, kind, change, process.env.ARSENAL_ACCOUNT_KEY);
  }
  if (command === 'decision' && ['released', 'rejected'].includes(key) && rest.length === 1) {
    const row = await decide({ db, catalog }, kind, issue, rest[0], key);
    check(row, 'Object not found or changed');
    return row;
  }
  if (command === 'migrate' && kind && !issue) return migrate(db, key, kind, storage);
  if (command === 'find' && issue && !rest.length) return search({ db, catalog: key }, kind, issue);
  if (command === 'get' && rest.length === 1) return retrieve(db, key, kind, issue, rest[0], storage);
  if (command === 'publish' && key && !kind) return publish(db, JSON.parse(await readFile(key, 'utf8')));
  if (command === 'report' && kind && !rest.length) return report(db, key, kind, issue);
  throw new Error(
    'Usage: serve | worker | work | account ACTION NAME [GRANTS.json] | stage-accounts EXPORT.jsonl | stage-scans SCANS.jsonl | stage-history HISTORY.jsonl | decision released|rejected REPO PATH SHA256 | migrate EXPORT.jsonl ROOT | find CATALOG REPO TERM | get CATALOG REPO PATH OUTPUT | publish SNAPSHOT.json | report REVISION KIND [ISSUE]',
  );
}

main(process.argv.slice(2))
  .then((result) => {
    if (result !== undefined) console.log(JSON.stringify(result, null, 2));
  })
  .catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
