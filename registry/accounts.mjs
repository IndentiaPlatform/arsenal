import { readFile } from 'node:fs/promises';
import { check } from './indentiadb.mjs';
import { account, read, validateGrants, validateName, effectiveGrants } from './state.mjs';

// Rerunning the same export must not reactivate an account, roll back a
// permission edit or replace an existing principal with the same login.
export async function stageAccounts(db, file) {
  const rows = (await readFile(file, 'utf8'))
    .trim()
    .split('\n')
    .map((line) => JSON.parse(line));
  const header = rows.shift(),
    footer = rows.pop();
  check(
    header?.type === 'header' &&
      footer?.type === 'complete' &&
      header.count === rows.length &&
      footer.count === rows.length,
    'Incomplete account export',
  );
  const logins = new Set(),
    ids = new Set();
  for (const row of rows) {
    validateName(row.name);
    validateGrants(row.grants);
    if (row.sources !== undefined) {
      const expected = effectiveGrants(row.grants.map((g) => ({ ...g, groupId: null })));
      check(
        JSON.stringify(effectiveGrants(row.sources)) === JSON.stringify(expected),
        'Inconsistent grant provenance',
      );
    }
    check(
      typeof row.sourceId === 'string' && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(row.sourceId),
      'Invalid source identity',
    );
    check(!logins.has(row.name) && !ids.has(row.sourceId), 'Duplicate account in export');
    logins.add(row.name);
    ids.add(row.sourceId);
  }
  let staged = 0;
  for (const row of rows) {
    const current = await read(db, 'accounts', row.name);
    if (current) {
      check(current.data.sourceId === row.sourceId, 'Account already owned by another identity');
      continue;
    }
    await account(db, row.name, {
      action: 'stage',
      sourceId: row.sourceId,
      grants: row.grants,
      sources: row.sources,
      wasAdmin: row.wasAdmin,
      wasActive: row.wasActive,
    });
    staged++;
  }
  return { staged, alreadyPresent: rows.length - staged };
}
