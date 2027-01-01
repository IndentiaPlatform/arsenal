// Run a real Arsenal and IndentiaDB in a private, disposable directory.
// The subprocesses inherit no credentials, client profiles or database settings.
import assert from 'node:assert/strict';
import { IndentiaDB } from '../../registry/indentiadb.mjs';
import { publish, report } from '../../registry/graph.mjs';
import { seedCatalog } from './catalog-fixture.mjs';
import { spawn } from 'node:child_process';
import { randomBytes, randomUUID, createHash } from 'node:crypto';
import { once } from 'node:events';
import { mkdtemp, mkdir, open, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

const engine = process.env.IG_BIN ? resolve(process.env.IG_BIN) : 'indentiagraph';
const command = process.argv[2] === '--with-engine' ? process.argv.slice(3) : null;
const withImport = ['--import', '--import-index'].includes(process.argv[2]);
const withIndex = ['--with-index', '--import-index'].includes(process.argv[2]);
if (process.argv[2] && !command && !withIndex && !withImport) throw Error('Unknown registry test mode');
if (command && !command.length) throw Error('Expected a command after --with-engine');
// IndentiaDB Community Edition has no search API, no SurrealDB engine and no
// tenant scope, and refuses to start when one of them is configured.
// install-test-engine.sh sets this when it takes the engine from the Community
// image. The modes without the index cover everything else, so an index run has
// nothing left to test there.
const community = process.env.INDENTIADB_TEST_EDITION === 'community';
if (withIndex && community) {
  if (withImport) for await (const chunk of process.stdin) void chunk;
  console.log('::notice title=Index run skipped::' + process.argv[2] + ' needs the search API, which IndentiaDB Community Edition does not have.');
  process.exit(0);
}
const arsenal = resolve(process.env.ARSENAL_TEST_BIN || 'target/debug/arsenal');
const work = await mkdtemp(join(process.env.ARSENAL_TEST_STATE_DIR || tmpdir(), 'arsenal-store-'));
const loopback = '127.0.0.1';
async function port() {
  const socket = createServer().listen(0, loopback);
  await once(socket, 'listening');
  const p = socket.address().port;
  await new Promise(resolve => socket.close(resolve));
  return p;
}
const ports = [await port(), await port()];
if (withIndex) ports.push(await port());
assert.equal(new Set(ports).size, ports.length);
const ig = 'http://' + loopback + ':' + ports[0];
const searchOrigin = withIndex ? 'http://' + loopback + ':' + ports[2] : null;
const origin = 'http://' + loopback + ':' + ports[1];
const key = () => randomBytes(32).toString('base64url');
const tenant = 'arsenal-' + randomUUID();
const token = 'igsvc_' + randomBytes(32).toString('hex');
const password = 'Local7!' + key();
const readerSecret = 'Reader9!' + key();
const env = { HOME: work, TMPDIR: work, LANG: 'en_US.UTF-8', PATH: process.env.PATH };
// Let Actions reap the isolated processes even if the harness is killed.
env.RUNNER_TRACKING_ID = process.env.RUNNER_TRACKING_ID;
const children = new Set();
const filename = name => join(work, name);

async function start(bin, args, extra, name) {
  const fd = await open(filename(name + '.log'), 'a', 0o600);
  const c = spawn(bin, args, { cwd: work, env: { ...env, ...extra }, stdio: ['ignore',fd.fd,fd.fd] });
  try { await once(c,"spawn"); } finally { await fd.close(); }
  return track(c);
}
function track(c) {
  children.add(c);
  c.once('exit', () => children.delete(c));
  return c;
}
async function stop(c) {
  if (!children.has(c)) return;
  const exited = once(c, 'exit');
  c.kill('SIGTERM');
  const timer = setTimeout(() => c.kill('SIGKILL'), 10000);
  try { await exited; } finally { clearTimeout(timer); }
}
async function wait(c, service, probe) {
  // Cold startup on a shared runner can outlast the old 30-second window.
  const deadline = performance.now() + 90_000;
  let last = 'no response';
  while (true) {
    if (!children.has(c)) throw Error(service + ' exited with ' + (c.exitCode ?? c.signalCode));
    const remaining = Math.ceil(deadline - performance.now());
    if (remaining <= 0) break;
    try {
      last = await probe(AbortSignal.timeout(Math.min(2_000, remaining)));
      if (last === null) return;
    } catch (error) {
      last = error.cause?.code ?? error.name;
    }
    await delay(Math.min(150, remaining));
  }
  throw Error(service + ' health check did not pass within 90 seconds (' + last + ')');
}
function health(url, headers) {
  return async signal => {
    const response = await fetch(url, {headers, signal});
    await response.body?.cancel();
    return response.status === 200 ? null : 'HTTP ' + response.status;
  };
}
async function startEngine() {
  const searchArgs = withIndex ? ['--es-port', String(ports[2]), '--es-bind-address', loopback] : [];
  const db = await start(engine,['serve','--config', filename('config.toml'),'--bind-address',loopback,'--port',String(ports[0]),...searchArgs],{
    ...(community ? {} : {SURREALDB_URL: 'surrealkv://'+filename('kv')}),
    IG_RDF_WAL_DIR:filename('wal'), RUST_LOG:'warn'
  }, 'engine');
  await wait(db, 'IndentiaDB', health(ig+'/health', {authorization:'Bearer '+token}));
  return db;
}
const appEnv = {
  ARSENAL_TENANT:tenant, INDENTIADB_URL:ig, INDENTIADB_TOKEN:token,
  ADMIN_PASSWORD:password, JWT_SECRET:key()+key(), AK_ENV_FILE:'/dev/null',
  BIND_ADDRESS:loopback+':'+ports[1], STORAGE_PATH:filename('storage'),
  GRPC_BIND_IP:loopback, GRPC_PORT:'0', ENVIRONMENT:'development',
  METRICS_BIND_IP:loopback, METRICS_PORT:'0',
  DISABLE_TELEMETRY:'true', RUST_LOG:'info',
};
if (process.env.ARSENAL_TEST_QUERY_TRACE) appEnv.ARSENAL_TEST_QUERY_TRACE='1';
if (withIndex) Object.assign(appEnv, {
  INDENTIADB_SEARCH_URL: searchOrigin, INDENTIADB_SEARCH_INDEX_PREFIX:'e2e-'
});
async function startApp(base=origin) {
  const app = await start(arsenal,[],{...appEnv,BIND_ADDRESS:new URL(base).host},'registry');
  await wait(app, 'Arsenal', health(base+'/health'));
  return app;
}
let bearer;
let destination=origin;
async function request(path, method='GET', body, expected=[200]) {
  const headers = {};
  if (bearer) headers.authorization='Bearer '+bearer;
  if (Buffer.isBuffer(body)) {
    headers['content-type']='application/octet-stream';
    headers['x-checksum-sha256']=createHash('sha256').update(body).digest('hex');
  } else if (body) {
    headers['content-type']='application/json';
    body=JSON.stringify(body);
  }
  const res=await fetch(destination+path,{method,headers,body,redirect:'manual',signal:AbortSignal.timeout(20000)});
  console.log(method,path,res.status);
  assert(expected.includes(res.status),path+' returned '+res.status);
  return res;
}
async function login(username='admin',secret=password) {
  bearer=undefined;
  const res=await request('/api/v1/auth/login','POST',{username,password:secret});
  bearer=(await res.json()).access_token;
  assert(bearer);
  assert.equal((await (await request('/api/v1/auth/me')).json()).username,username);
}
const path='log4j-core/2.14.1/log4j-core-2.14.1.jar';
const bytes=Buffer.from('isolated registry fixture '+randomUUID());
async function waitForIndex(app, expected) {
  const index=searchOrigin+'/e2e-artifacts';
  await wait(app, 'Arsenal search index', async signal => {
    const refreshed = await fetch(index+'/_refresh', {method:'POST', signal});
    await refreshed.body?.cancel();
    if (!refreshed.ok) return 'refresh HTTP ' + refreshed.status;
    const response = await fetch(index+'/_count', {signal});
    if (!response.ok) {
      await response.body?.cancel();
      return 'count HTTP ' + response.status;
    }
    const {count} = await response.json();
    return count === expected ? null : 'expected ' + expected + ', got ' + count;
  });
}
async function verifyIndex(app) {
  await waitForIndex(app,withImport ? 2 : 1);
  const hits=(await (await request('/api/v1/search/quick?q=log4k')).json()).results;
  assert.deepEqual(hits.map(hit=>hit.path),[path]);
  console.log('Verified the IndentiaDB search index and typo-tolerant API query');
}
// Only the isolated fixture from full_import_e2e is accepted here. Its bytes
// live outside the registry archive, as they do during an actual cutover.
async function importFixture() {
  assert(process.env.ARSENAL_TEST_FIXTURE_PASSWORD);
  const chunks=[];
  for await (const chunk of process.stdin) chunks.push(chunk);
  const archive=Buffer.concat(chunks);
  const rows=archive.toString().trim().split('\n').map(line=>JSON.parse(line)).filter(x=>x.row);
  const find=name=>rows.find(x=>x.table===name)?.row;
  const original=find('artifacts');
  const blob=Buffer.from('existing artifact');
  assert.equal(original.path,'example/former-library.jar');
  assert.equal(original.checksum_sha256,createHash('sha256').update(blob).digest('hex'));
  assert.equal(find('repositories').key,'oldpkg');
  assert.equal(find('scan_queue').cache_path,original.storage_key);
  assert.equal(find('scan_queue').state,'pending');
  assert.equal(find('permissions').target_id,original.repository_id);
  const importer=resolve(process.env.ARSENAL_TEST_IMPORTER || 'target/debug/arsenal-import');
  const child=spawn(importer,['--new-tenant',tenant],{
    env:{...env,INDENTIADB_URL:ig,ARSENAL_TENANT:tenant,INDENTIADB_TOKEN:token},
    stdio:['pipe','inherit','inherit']
  });
  const done=once(child,'exit');
  child.stdin.end(archive);
  assert.equal((await done)[0],0);
  await mkdir(filename('oldpkg/existing'),{recursive:true});
  await writeFile(filename('oldpkg/existing/object'),blob);
  const download='/api/v1/repositories/oldpkg/download/'+original.path;
  const search=async()=> (await (await request('/api/v1/search/quick?q=former')).json()).results;
  return async function verifyImported(revoke) {
    await login('migrated',process.env.ARSENAL_TEST_FIXTURE_PASSWORD);
    assert.deepEqual((await search()).map(hit=>hit.id),[original.id]);
    const checksum=await request('/api/v1/search/checksum?checksum='+original.checksum_sha256);
    assert.deepEqual((await checksum.json()).artifacts.map(hit=>hit.id),[original.id]);
    assert.deepEqual(Buffer.from(await (await request(download)).arrayBuffer()),blob);
    if (revoke) {
      const reader=bearer;
      await login();
      await request('/api/v1/permissions/'+find('permissions').id,'DELETE',undefined,[200,204]);
      bearer=reader;
      assert.deepEqual(await search(),[]);
      await request(download,'GET',undefined,[403,404]);
    }
    console.log('Verified imported credentials, CIDR grant, search identifier, checksum and bytes');
  };
}
async function verifyGraph(db, revision, fixture) {
  const rows = async (name, issue) => (await report(db,revision,name,issue)).rows;
  assert.deepEqual((await rows('applications','CVE-2021-44228')).map(r=>r.application),['Checkout']);
  assert.deepEqual((await rows('licenses')).map(r=>r.license),['GPL-3.0-only']);
  assert.deepEqual((await rows('rejected')).map(r=>r.workload).sort(),fixture.workloads.slice(0,2).map(w=>w.id).sort());
  assert.deepEqual((await rows('rebuilds','DEMO-BASE')).map(r=>r.build).sort(),['checkout/42','runtime/8']);
  assert.deepEqual((await rows('suppliers')).map(r=>[r.supplier,r.risks]),[['Example',2],['Apache',1]]);
  console.log('Verified five supply chain reports against the authenticated graph');
}
async function searchSurfaces(permitted) {
  const sha=createHash('sha256').update(bytes).digest('hex');
  const advanced=(await (await request('/api/v1/search/advanced?query=log4j&format=generic&repository_key=libs')).json()).items;
  const checksums=(await (await request('/api/v1/search/checksum?checksum='+sha)).json()).artifacts;
  const recent=await (await request('/api/v1/search/recent')).json();
  const suggestions=(await (await request('/api/v1/search/suggest?prefix=log4j')).json()).suggestions;
  const trending=await (await request('/api/v1/search/trending')).json();
  for(const [surface,list] of Object.entries({advanced,checksums,recent,trending})){
    assert.equal(list.some(hit=>hit.path===path),permitted,surface+' visibility');
  }
  assert.equal(suggestions.some(value=>value.includes('log4j')),permitted,'suggest visibility');
}
async function verify() {
  const hits=(await (await request('/api/v1/search/quick?q=log4j')).json()).results;
  assert.equal(hits.length,1);
  assert.equal(hits[0].path,path);
  await searchSurfaces(true);
  const data=await request('/api/v1/repositories/libs/download/'+path);
  assert.deepEqual(Buffer.from(await data.arrayBuffer()),bytes);
  return hits[0].id;
}
async function checkDenied() {
  const hits=(await (await request('/api/v1/search/quick?q=log4j')).json()).results;
  assert.deepEqual(hits,[]);
  await searchSurfaces(false);
  await request('/api/v1/repositories/libs/download/'+path,'GET',undefined,[403,404]);
}
let success=false;
try {
  await mkdir(filename('wal'));
  await mkdir(filename('storage'));
  await writeFile(filename('token'),token,{mode:0o600});
  await writeFile(filename('security.toml'),[
    '[authentication]','enabled=true','allow_anonymous=false',
    '[[authentication.service_tokens]]','enabled=true','subject="registry-test"','roles=["writer"]',
    'token_file='+JSON.stringify(filename('token')),'tenant='+JSON.stringify(tenant),
    ...(community ? [] : ['[acl]','require_tenant_scope=true','default_access="allow_all"'])
  ].join('\n'));
  await writeFile(filename('config.toml'),[
    '[server]','bind_address="127.0.0.1"','port='+ports[0],'[cluster]','enabled=false',
    '[elasticsearch_compat]','enabled='+withIndex,'[security]','auth_config_path='+JSON.stringify(filename('security.toml'))
  ].join('\n'));
  let db=await startEngine();
  if (command) {
    const child=track(spawn(command[0],command.slice(1),{
      stdio:'inherit',
      env:{...process.env, INDENTIADB_URL:ig, ARSENAL_TENANT:tenant,
        INDENTIADB_TOKEN:token, JWT_SECRET:key(), AK_TESTS_REQUIRE_DB:'1'}
    }));
    // Forward cancellation and let finally shut down the engine and remove its state.
    let cancelled = false;
    const cancel = () => {
      cancelled = true;
      void stop(child);
    };
    process.once('SIGINT', cancel);
    process.once('SIGTERM', cancel);
    const [exit] = await once(child, 'exit');
    process.off('SIGINT', cancel);
    process.off('SIGTERM', cancel);
    process.exitCode = cancelled ? 1 : (exit ?? 1);
    success = process.exitCode === 0;
  } else {
    const verifyImported=withImport ? await importFixture() : null;
    const graph=new IndentiaDB(appEnv);
    const inventory=JSON.parse(await readFile(new URL('../../registry/example.json',import.meta.url),'utf8'));
    const {revision}=await publish(graph,inventory);
    await verifyGraph(graph,revision,inventory);
    let app=await startApp();
    await request('/readyz');
    if (verifyImported) {
      if (withIndex) await waitForIndex(app,1);
      await verifyImported(false);
    }
    await login();
    await request('/api/v1/repositories','POST',{key:'libs',name:'Private libraries',format:'generic',repo_type:'local',visibility:'private'},[200,201]);
    await request('/api/v1/repositories/libs/artifacts/'+path,'PUT',bytes,[200,201]);
    if (withIndex) await verifyIndex(app);
    const id=await verify();
    assert(id);
    const verifyCatalog = !withIndex && !withImport ? await seedCatalog(request, work) : null;
    const repo=await (await request('/api/v1/repositories/libs')).json();
    const account=await (await request('/api/v1/users','POST',{
      username:'reader',password:readerSecret,email:'reader@example.invalid',is_admin:false
    },[200,201])).json();
    assert(account.user.id && repo.id);
    const admin=bearer;
    await login('reader',readerSecret);
    await checkDenied();
    bearer=admin;
    const grant=await (await request('/api/v1/permissions','POST',{
      principal_type:'user',principal_id:account.user.id,
      target_type:'repository',target_id:repo.id,actions:['read']
    },[200,201])).json();
    assert(grant.id);
    await login('reader',readerSecret);
    assert.equal(await verify(),id);
    await stop(app);
    await stop(db);
    db=await startEngine();
    await verifyGraph(graph,revision,inventory);
    app=await startApp();
    assert.equal((await (await request('/api/v1/auth/me')).json()).username,'reader');
    if (verifyImported) await verifyImported(true);
    await login();
    if (verifyCatalog) await verifyCatalog();
    if (withIndex) await verifyIndex(app);
    assert.equal(await verify(),id);
    const adminAfterRestart=bearer;
    // Apply permission changes on one process and read on a second process
    // using the same token, including after both kinds of revocation.
    const replicaBase='http://'+loopback+':'+await port();
    const replica=await startApp(replicaBase);
    destination=replicaBase;
    await login('reader',readerSecret);
    assert.equal(await verify(),id);
    const reader=bearer;
    destination=origin;
    bearer=adminAfterRestart;
    await request('/api/v1/permissions/'+grant.id,'DELETE',undefined,[200,204]);
    destination=replicaBase;
    bearer=reader;
    await checkDenied();
    destination=origin;
    bearer=adminAfterRestart;
    const group=await (await request('/api/v1/groups','POST',{name:'library-users'},[200,201])).json();
    assert(group.id);
    await request('/api/v1/permissions','POST',{principal_type:'group',principal_id:group.id,target_type:'repository',target_id:repo.id,actions:['read']},[200,201]);
    const members='/api/v1/groups/'+group.id+'/members';
    await request(members,'POST',{user_ids:[account.user.id]},[200,201,204]);
    destination=replicaBase;
    bearer=reader;
    assert.equal(await verify(),id);
    destination=origin;
    bearer=adminAfterRestart;
    await request(members,'DELETE',{user_ids:[account.user.id]},[200,204]);
    destination=replicaBase;
    bearer=reader;
    await checkDenied();
    await stop(replica);
    destination=origin;
    console.log('Verified direct and group authorization changes across two registry processes');
    await stop(db);
    await request('/readyz','GET',undefined,[503]);
    bearer=adminAfterRestart;
    await request('/api/v1/search/quick?q=log4j','GET',undefined,[503]);
    await stop(app);
    const log=await readFile(filename('registry.log'),'utf8');
    assert(!log.includes('unsupported registry query'), 'A registry query was rejected during the test');
    if (withIndex) {
      assert(log.includes('IndentiaDB indexes configured'));
      assert(!/quick search (failed|timed out)/i.test(log),'Quick search fell back to the projection');
    }
    success=true;
    console.log('Verified authenticated search, byte identity, cold restart and loss of IndentiaDB');
  }
}finally{
  for(const child of [...children].reverse()) await stop(child);
  await rm(filename('token'),{force:true});
  if (success || !process.env.ARSENAL_TEST_KEEP_LOGS) await rm(work,{recursive:true,force:true});
  else console.log('Private test logs:',work);
}
