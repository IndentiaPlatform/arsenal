import { randomUUID, timingSafeEqual } from 'node:crypto';
import { check, literal, sha } from './indentiadb.mjs';

// Each mutable record is one versioned literal. Both the comparison and
// replacement happen inside ONE conditional update, including on first use.
// No read/modify/write sequence of separate DELETE and INSERT requests.
export function graph(db, collection) {
  check(['accounts', 'jobs', 'objects', 'modelSchedules', 'registrySettings'].includes(collection), 'Unexpected collection');
  return '<' + db.ns + collection + '>';
}

function subject(db, collection, key) {
  return '<' + db.ns + collection + '/' + sha(key) + '>';
}

export async function read(db, collection, key) {
  const rows = await db.select(
    `SELECT ?v WHERE { GRAPH ${graph(db, collection)} { ${subject(db, collection, key)} a:value ?v } }`,
  );
  if (!rows.length) return null;
  check(rows.length === 1, 'Conflicting versions');
  const current = JSON.parse(rows[0].v);
  check(current.key === key && current.version, 'Record identity mismatch');
  return current;
}

export async function replace(db, collection, key, previous, data) {
  const record = { key, version: randomUUID(), data };

  // Change searchable properties in the same conditional update. A search
  // cannot see a stale digest and workers need not load completed reports.
  function facets(value) {
    if (!value) return [];
    if (collection === 'objects') {
      return [
        'a:repository ' + literal(value.repository),
        'a:path ' + literal(value.path),
        'a:sha256 ' + literal(value.sha256),
      ];
    }
    if (collection === 'jobs' && ['pending', 'running'].includes(value.state)) return ['a:queued "yes"'];
    return [];
  }
  const old = facets(previous?.data),
    next = facets(data);
  const added = next.filter((f) => !old.includes(f));
  const removed = old.filter((f) => !next.includes(f));
  const entry = (value, extra = []) =>
    'GRAPH ' +
    graph(db, collection) +
    ' { ' +
    subject(db, collection, key) +
    ' ' +
    ['a:value ' + value, ...extra].join(' ; ') +
    ' }';
  const after = entry(literal(JSON.stringify(record)), added);
  const before = previous && entry(literal(JSON.stringify(previous)), removed);
  const statement = before
    ? 'DELETE { ' + before + ' } INSERT { ' + after + ' } WHERE { ' + before + ' }'
    : 'INSERT { ' + after + ' } WHERE { FILTER NOT EXISTS { ' + entry('?previous') + ' } }';
  const count = await db.update(statement);
  if (count === 0) return null;
  check(
    count === (before ? 2 : 1) + added.length + removed.length,
    'Conditional update was not acknowledged',
  );
  return record;
}

const accountName = /^[a-zA-Z0-9_][a-zA-Z0-9@._+-]{0,254}$/;
export function validateName(name) {
  check(typeof name === 'string' && accountName.test(name), 'Invalid account name');
}
export function validateGrants(grants) {
  check(Array.isArray(grants), 'Expected grants');
  for (const grant of grants) {
    check(
      typeof grant.repository === 'string' && /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,254}$/.test(grant.repository),
      'Invalid repository',
    );
    check(
      Array.isArray(grant.actions) &&
        grant.actions.length &&
        grant.actions.every((a) => ['read', 'write', 'delete'].includes(a)),
      'Invalid permissions',
    );
    check(
      Object.keys(grant).every((k) => ['repository', 'actions'].includes(k)),
      'Unsupported permission constraint',
    );
  }
}

export function effectiveGrants(sources) {
  check(Array.isArray(sources), 'Invalid permission sources');
  const grants = new Map();
  for (const { groupId, repository, actions } of sources) {
    check(
      groupId === null ||
        (typeof groupId === 'string' && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(groupId)),
      'Invalid group identity',
    );
    validateGrants([{ repository, actions }]);
    if (!grants.has(repository)) grants.set(repository, new Set());
    for (const action of actions) grants.get(repository).add(action);
  }
  return [...grants.keys()]
    .sort()
    .map((repository) => ({ repository, actions: [...grants.get(repository)].sort() }));
}

// Only the operator CLI can create accounts or elevate an identity.
// API keys are independent high-entropy secrets. Bind the verifier
// to the tenant and login. Rotation or disabling invalidates it immediately.
function verifier(db, name, token) {
  check(
    typeof token === 'string' && /^[A-Za-z0-9_-]{43,128}$/.test(token),
    'Expected a random base64url account key (32+ bytes)',
  );
  return sha(JSON.stringify([db.tenant, name, token]));
}

export async function account(db, name, change, token) {
  validateName(name);
  const current = await read(db, 'accounts', name);
  if (!current) check(['create', 'admin', 'stage'].includes(change.action), 'Unknown account');
  const data = current ? { ...current.data } : { active: false, admin: false, grants: [] };
  switch (change.action) {
    case 'stage':
      check(!current, 'Account already exists');
      data.sourceId = change.sourceId;
      data.wasAdmin = change.wasAdmin === true;
      data.wasActive = change.wasActive === true;
      if (change.sources) data.sources = change.sources;
      data.grants = change.grants;
      validateGrants(data.grants);
      break;
    case 'admin':
    case 'create':
      check(!current, 'Account already exists');
      data.admin = change.action === 'admin';
      data.active = true;
      data.verifier = verifier(db, name, token);
      break;
    case 'restore-admin':
      check(
        data.sourceId && data.wasActive && data.wasAdmin && !data.active && !data.admin,
        'No inactive source administrator to restore',
      );
      data.admin = true;
      data.verifier = verifier(db, name, token);
      data.active = true;
      break;
    case 'revoke-group':
      check(
        data.sources?.some((s) => s.groupId && s.groupId === change.groupId),
        'Unknown inherited grant',
      );
      data.sources = data.sources.filter((s) => s.groupId !== change.groupId);
      data.grants = effectiveGrants(data.sources);
      break;
    case 'rotate':
      data.verifier = verifier(db, name, token);
      data.active = true;
      break;
    case 'disable':
      data.active = false;
      delete data.verifier;
      break;
    case 'permissions':
      delete data.sources;
      validateGrants(change.grants);
      data.grants = change.grants;
      break;
    default:
      throw new Error('Unsupported account operation');
  }
  check(await replace(db, 'accounts', name, current, data), 'Concurrent account change, reload first');
  return { name, active: data.active, admin: data.admin, grants: data.grants };
}

export async function authenticate(db, header) {
  const match = /^Bearer ([a-zA-Z0-9_][a-zA-Z0-9@._+-]{0,254}):([A-Za-z0-9_-]{43,128})$/.exec(header ?? '');
  if (!match) return null;
  const [, name, token] = match;
  const user = (await read(db, 'accounts', name))?.data;
  const actual = Buffer.from(verifier(db, name, token), 'hex');
  const stored = Buffer.from(user?.verifier ?? '0'.repeat(64), 'hex');
  if (!timingSafeEqual(actual, stored) || user?.active !== true) return null;
  return { name, admin: user.admin === true, grants: user.grants };
}

export function permits(identity, repository, action) {
  return (
    identity.admin || identity.grants.some((g) => g.repository === repository && g.actions.includes(action))
  );
}
