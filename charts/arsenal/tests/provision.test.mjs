// node --test charts/arsenal/tests/provision.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { Provisioner, same } from "../files/provision.mjs";

/** An in-memory Arsenal with just the routes the provisioner calls. */
function fakeArsenal(state = {}) {
  const db = { repos: {}, connectors: {}, groups: [], permissions: [], peers: [], sync: [], lifecycle: [], ...state };
  const writes = [];
  let next = 1;
  const collections = {
    "/api/v1/groups": "groups", "/api/v1/permissions": "permissions", "/api/v1/peers": "peers",
    "/api/v1/sync-policies": "sync", "/api/v1/admin/lifecycle": "lifecycle",
  };
  const answer = (status, body) => new Response(body === undefined ? null : JSON.stringify(body), { status });
  const fetchImpl = async (url, { method = "GET", body } = {}) => {
    const { pathname, searchParams } = new URL(url);
    const data = body ? JSON.parse(body) : undefined;
    if (method !== "GET" && searchParams.get("mode") !== "plan") writes.push([method, pathname, data]);
    if (pathname === "/api/v1/admin/config/import") {
      const create = data.document.repositories.map((r) => r.key).filter((k) => !db.repos[k]);
      const missing = data.document.repositories.filter((r) => r.needs && !data.secrets[r.needs]).map((r) => r.needs);
      if (searchParams.get("mode") === "apply") for (const r of data.document.repositories) db.repos[r.key] ??= { id: `id-${r.key}`, repo_type: r.repo_type };
      return answer(200, { create, update: [], unchanged: [], not_in_document: [], missing_secrets: missing, errors: [], applicable: missing.length === 0 });
    }
    const repo = pathname.match(/^\/api\/v1\/repositories\/(.+)$/);
    if (repo) return db.repos[repo[1]] ? answer(200, db.repos[repo[1]]) : answer(404, {});
    const connector = pathname.match(/^\/service\/rest\/v1\/repositories\/docker\/(?:hosted|group)\/(.+)$/);
    if (connector) {
      if (method === "GET") return answer(200, { name: connector[1], url: "x", storage: { a: 1 }, docker: { httpPort: null }, ...db.connectors[connector[1]] });
      db.connectors[connector[1]] = data;
      return answer(204);
    }
    const base = Object.keys(collections).find((c) => pathname === c || pathname.startsWith(`${c}/`));
    const rows = db[collections[base]];
    if (method === "GET") {
      const page = Number(searchParams.get("page"));
      return answer(200, base.endsWith("lifecycle") ? rows : { items: rows.slice((page - 1) * 100, page * 100) });
    }
    if (method === "POST") {
      const row = { id: `new-${next++}`, ...data };
      rows.push(row);
      return answer(200, row);
    }
    return answer(200, Object.assign(rows.find((r) => pathname.endsWith(`/${r.id}`)), data));
  };
  return { db, writes, fetchImpl };
}

const provisioner = (fake, options) => {
  const lines = [];
  const p = new Provisioner({ url: "http://arsenal/", fetchImpl: fake.fetchImpl, log: (l) => lines.push(l), ...options });
  return Object.assign(p, { lines });
};

const document = { schema_version: 1, repositories: [{ key: "hosted", repo_type: "local" }, { key: "remote", repo_type: "remote" }] };
const settings = {
  dockerConnectors: [{ repository: "hosted", port: 5000, forceBasicAuth: true }],
  groups: [{ name: "dev", description: "Team" }],
  permissions: [{ group: "dev", repository: "hosted", actions: ["read", "write"] }],
  peers: [{ name: "homelab", endpointUrl: "https://peer" }],
  syncPolicies: [{ name: "push", repositories: ["hosted"], peers: ["homelab"], replication_mode: "push" }],
  lifecyclePolicies: [{ name: "old", repositories: ["hosted"], policy_type: "max_age_days", config: { days: 90 } }],
};
const secrets = { "peer/homelab": "peer-secret" };

test("a second run writes nothing", async () => {
  const fake = fakeArsenal();
  await provisioner(fake).run(settings, document, secrets);
  assert.deepEqual(fake.writes.map(([m, p]) => `${m} ${p}`), [
    "POST /api/v1/admin/config/import",
    "PUT /service/rest/v1/repositories/docker/hosted/hosted",
    "POST /api/v1/groups",
    "POST /api/v1/permissions",
    "POST /api/v1/peers",
    "POST /api/v1/sync-policies",
    "POST /api/v1/admin/lifecycle",
  ]);
  assert.deepEqual(fake.db.sync[0].repo_selector, { match_repos: ["id-hosted"] });
  assert.deepEqual(fake.db.sync[0].peer_selector, { match_peers: ["new-3"] });
  assert.deepEqual(fake.db.connectors.hosted.storage, { a: 1 }, "the rest of the repository document is kept");
  fake.writes.length = 0;
  await provisioner(fake).run(settings, document, secrets);
  assert.deepEqual(fake.writes, []);
});

test("a changed value is updated in place", async () => {
  const fake = fakeArsenal();
  await provisioner(fake).run(settings, document, secrets);
  fake.writes.length = 0;
  await provisioner(fake).run({
    ...settings,
    permissions: [{ ...settings.permissions[0], actions: ["read"] }],
    lifecyclePolicies: [{ ...settings.lifecyclePolicies[0], config: { days: 30 } }],
  }, document, secrets);
  assert.deepEqual(fake.writes.map(([m]) => m), ["PUT", "PATCH"]);
  assert.deepEqual(fake.writes[1][2], { config: { days: 30 } }, "only the changed field is sent");
});

test("a dry run writes nothing", async () => {
  const fake = fakeArsenal({ repos: { hosted: { id: "h", repo_type: "local" } } });
  const p = provisioner(fake, { dryRun: true });
  await p.run({ ...settings, syncPolicies: [] }, document, secrets);
  assert.deepEqual(fake.writes, []);
  assert.ok(p.lines.includes("would create permission dev on hosted"));
});

test("secrets are never logged and peer keys never sent with the import", async () => {
  const fake = fakeArsenal();
  const p = provisioner(fake);
  await p.run(settings, document, { ...secrets, "upstream_auth/x": "hub-secret" });
  assert.doesNotMatch(p.lines.join("\n"), /secret/);
  assert.deepEqual(fake.writes[0][2].secrets, { "upstream_auth/x": "hub-secret" });
});

test("a refused plan stops before any write", async () => {
  const fake = fakeArsenal();
  const refused = { repositories: [{ key: "r", repo_type: "remote", needs: "upstream_auth/r" }] };
  await assert.rejects(provisioner(fake).run(settings, refused, secrets), /no secret for upstream_auth\/r/);
  assert.deepEqual(fake.writes, []);
});

test("a connector on a remote repository is refused", async () => {
  const fake = fakeArsenal();
  const connectors = [{ repository: "remote", port: 5000, forceBasicAuth: true }];
  await assert.rejects(provisioner(fake).run({ dockerConnectors: connectors }, document, {}), /only local and virtual/);
});

test("SSO-owned groups keep their description", async () => {
  const fake = fakeArsenal({ groups: [{ id: "g", name: "dev", description: "from the IdP", external_source: "oidc" }] });
  await provisioner(fake).run({ groups: settings.groups }, null, {});
  assert.deepEqual(fake.writes, []);
});

test("listings longer than one page are read in full", async () => {
  const groups = Array.from({ length: 100 }, (_, i) => ({ id: `g${i}`, name: `g${i}` }));
  const fake = fakeArsenal({ groups: [...groups, { id: "dev", name: "dev", description: "Team" }] });
  await provisioner(fake).run({ groups: settings.groups }, null, {});
  assert.deepEqual(fake.writes, []);
});

test("server-side empty defaults do not count as a difference", () => {
  assert.ok(same({ match_repos: ["b", "a"] }, { match_repos: ["a", "b"], match_labels: {}, match_pattern: null }));
  assert.ok(!same({ match_repos: ["a"] }, { match_repos: ["a"], match_labels: { env: "prod" } }));
  assert.ok(!same({ enabled: false }, { enabled: true }));
});

test("waiting for an instance that stays down reports why", async () => {
  const down = { fetchImpl: async () => new Response("", { status: 503 }) };
  await assert.rejects(provisioner(down).waitUntilReady(0, 1), /not ready after 0s: HTTP 503/);
});

test("the script runs when started through a symlink, as a ConfigMap mounts it", () => {
  const dir = mkdtempSync(join(tmpdir(), "provision-"));
  try {
    const link = join(dir, "provision.mjs");
    symlinkSync(fileURLToPath(new URL("../files/provision.mjs", import.meta.url)), link);
    const run = spawnSync(process.execPath, [link], { env: { PROVISION_SETTINGS: join(dir, "missing.json") }, encoding: "utf8" });
    assert.equal(run.status, 1);
    assert.match(run.stderr, /provisioning failed: ENOENT/);
  } finally {
    rmSync(dir, { recursive: true });
  }
});

test("a rate limited request waits for Retry-After and is repeated", async () => {
  const waits = [];
  let calls = 0;
  const p = new Provisioner({
    url: "http://arsenal", log: () => {}, sleepImpl: async (ms) => waits.push(ms),
    fetchImpl: async () => ++calls < 3
      ? new Response("slow down", { status: 429, headers: { "retry-after": "7" } })
      : new Response(JSON.stringify({ access_token: "t" })),
  });
  await p.login({ username: "admin", password: "x" });
  assert.deepEqual(waits, [7000, 7000]);
  assert.equal(p.token, "t");
});

test("the repositories are planned again after a connector changed, not otherwise", async () => {
  const fake = fakeArsenal({ repos: { hosted: { id: "h", repo_type: "local" } } });
  let plans = 0;
  const fetchImpl = (url, options) => {
    if (url.includes("mode=plan")) plans++;
    return fake.fetchImpl(url, options);
  };
  const settings = { dockerConnectors: [{ repository: "hosted", port: 5000, forceBasicAuth: true }] };
  const document = { repositories: [{ key: "hosted", repo_type: "local" }] };
  await provisioner({ fetchImpl }).run(settings, document, {});
  assert.equal(plans, 2);
  await provisioner({ fetchImpl }).run(settings, document, {});
  assert.equal(plans, 3);
});
