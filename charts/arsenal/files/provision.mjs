// Applies the chart's `provisioning` and `dockerConnectors` values through the
// Arsenal API. Runs as a Helm post-install/post-upgrade hook in the
// registry-worker image, so it uses nothing outside Node.js itself.
//
// It converges and never deletes: something removed from the values stays on
// the instance. Request bodies are never logged, because they carry secrets.
import { readFileSync, realpathSync } from "node:fs";
import { pathToFileURL } from "node:url";

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const isEmpty = (v) =>
  v === null || v === undefined || v === false || v === "" ||
  (Array.isArray(v) && v.length === 0) || (isObject(v) && Object.values(v).every(isEmpty));

/** Equality that treats a field the server filled with an empty default as absent. */
export function same(want, have) {
  if (isEmpty(want) && isEmpty(have)) return true;
  if (Array.isArray(want) && Array.isArray(have)) {
    const sorted = (list) => list.map((v) => JSON.stringify(v)).sort();
    return JSON.stringify(sorted(want)) === JSON.stringify(sorted(have));
  }
  if (isObject(want) && isObject(have)) {
    return [...new Set([...Object.keys(want), ...Object.keys(have)])].every((k) => same(want[k], have[k]));
  }
  return want === have;
}

const changedFields = (want, have) => Object.keys(want).filter((k) => !same(want[k], have[k]));

export class Provisioner {
  constructor({ url, dryRun = false, log = console.log, fetchImpl = fetch, sleepImpl = sleep }) {
    this.url = url.replace(/\/+$/, "");
    this.dryRun = dryRun;
    this.log = log;
    this.fetch = fetchImpl;
    this.sleep = sleepImpl;
    this.repositories = new Map();
  }

  async request(method, path, body, { allow = [] } = {}) {
    const send = () => this.fetch(this.url + path, {
      method,
      headers: {
        ...(this.token ? { authorization: `Bearer ${this.token}` } : {}),
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(300_000),
    });
    let response = await send();
    // A refused request was not carried out, so repeating a write is safe.
    for (let attempt = 1; response.status === 429 && attempt <= 5; attempt++) {
      const seconds = Math.min(Number(response.headers.get("retry-after")) || 10, 120);
      this.log(`rate limited, next attempt in ${seconds}s`);
      await response.arrayBuffer();
      await this.sleep(seconds * 1000);
      response = await send();
    }
    const text = await response.text();
    if (allow.includes(response.status)) return null;
    if (!response.ok) throw new Error(`${method} ${path}: HTTP ${response.status} ${text.slice(0, 1000)}`);
    if (!text) return {};
    try {
      return JSON.parse(text);
    } catch {
      throw new Error(`${method} ${path}: HTTP ${response.status} with a body that is not JSON`);
    }
  }

  async write(what, method, path, body) {
    this.log(`${this.dryRun ? "would " : ""}${what}`);
    return this.dryRun ? null : this.request(method, path, body);
  }

  async waitUntilReady(timeoutSeconds, intervalMs = 5000) {
    const deadline = Date.now() + timeoutSeconds * 1000;
    for (let last = ""; ; await sleep(intervalMs)) {
      try {
        const response = await this.fetch(`${this.url}/readyz`, { signal: AbortSignal.timeout(10_000) });
        await response.arrayBuffer();
        if (response.ok) return;
        last = `HTTP ${response.status}`;
      } catch (error) {
        last = error.cause?.code ?? error.message;
      }
      if (Date.now() >= deadline) throw new Error(`Arsenal is not ready after ${timeoutSeconds}s: ${last}`);
    }
  }

  async login({ token, username, password }) {
    if (token) {
      this.token = token;
      return;
    }
    const answer = await this.request("POST", "/api/v1/auth/login", { username, password });
    if (!answer.access_token) throw new Error(`login as ${username} returned no access token`);
    this.token = answer.access_token;
  }

  async list(path) {
    const items = [];
    for (let page = 1; ; page++) {
      const answer = await this.request("GET", `${path}?page=${page}&per_page=100`);
      if (Array.isArray(answer)) return answer;
      items.push(...answer.items);
      if (answer.items.length < 100) return items;
    }
  }

  async repository(key) {
    if (!this.repositories.has(key)) {
      const found = await this.request("GET", `/api/v1/repositories/${encodeURIComponent(key)}`, undefined, { allow: [404] });
      if (!found) {
        const hint = this.dryRun ? " (a dry run does not create the repositories other settings refer to)" : "";
        throw new Error(`repository ${key} does not exist${hint}`);
      }
      this.repositories.set(key, found);
    }
    return this.repositories.get(key);
  }

  async importRepositories(document, secrets) {
    const body = { document, secrets };
    const plan = await this.request("POST", "/api/v1/admin/config/import?mode=plan", body);
    for (const key of plan.create) this.log(`repository ${key}: create`);
    for (const { key, changes } of plan.update) this.log(`repository ${key}: update ${changes.join(", ")}`);
    this.log(`repositories: ${plan.create.length} to create, ${plan.update.length} to update, ${plan.unchanged.length} unchanged`);
    if (plan.not_in_document.length) this.log(`not in the values, left alone: ${plan.not_in_document.join(", ")}`);
    if (!plan.applicable) {
      throw new Error(`repository configuration refused: ${[...plan.errors, ...plan.missing_secrets.map((s) => `no secret for ${s}`)].join("; ")}`);
    }
    if (this.dryRun || plan.create.length + plan.update.length === 0) return;
    await this.request("POST", "/api/v1/admin/config/import?mode=apply", body);
  }

  async dockerConnector({ repository: key, port, forceBasicAuth }) {
    const { repo_type: type } = await this.repository(key);
    // A proxy's document answers its upstream password redacted, and the PUT
    // replaces the whole document: writing it back would lose the password.
    const kind = { local: "hosted", virtual: "group" }[type];
    if (!kind) throw new Error(`docker connector on ${key}: only local and virtual repositories are supported, this one is ${type}`);
    const path = `/service/rest/v1/repositories/docker/${kind}/${encodeURIComponent(key)}`;
    const { url: _url, ...current } = await this.request("GET", path);
    const docker = { httpPort: port, forceBasicAuth };
    if (changedFields(docker, current.docker ?? {}).length === 0) {
      this.log(`docker connector ${key}: unchanged`);
      return false;
    }
    await this.write(`set docker connector ${key} to port ${port}`, "PUT", path, {
      ...current,
      docker: { v1Enabled: false, ...current.docker, pathEnabled: null, ...docker },
    });
    return !this.dryRun;
  }

  async groups(wanted) {
    const existing = new Map((await this.list("/api/v1/groups")).map((g) => [g.name, g]));
    for (const { name, description = "" } of wanted) {
      const group = existing.get(name);
      if (!group) {
        const created = await this.write(`create group ${name}`, "POST", "/api/v1/groups", { name, description });
        if (created) existing.set(name, created);
      } else if (group.external_source || same(description, group.description)) {
        this.log(`group ${name}: unchanged`);
      } else {
        await this.write(`update group ${name}`, "PUT", `/api/v1/groups/${group.id}`, { name, description });
      }
    }
    return existing;
  }

  async permissions(wanted, groups) {
    const existing = await this.list("/api/v1/permissions");
    for (const { group, repository, actions, conditions } of wanted) {
      const label = `permission ${group} on ${repository}`;
      const principal = groups.get(group);
      if (!principal) {
        if (this.dryRun) {
          this.log(`would create ${label}`);
          continue;
        }
        throw new Error(`${label}: group ${group} does not exist; list it under provisioning.groups`);
      }
      const want = {
        principal_type: "group",
        principal_id: principal.id,
        target_type: "repository",
        target_id: (await this.repository(repository)).id,
        actions,
        conditions: conditions ?? {},
      };
      const have = existing.find((p) => ["principal_type", "principal_id", "target_type", "target_id"].every((k) => p[k] === want[k]));
      if (!have) await this.write(`create ${label}`, "POST", "/api/v1/permissions", want);
      else if (changedFields(want, have).length === 0) this.log(`${label}: unchanged`);
      else await this.write(`update ${label}`, "PUT", `/api/v1/permissions/${have.id}`, want);
    }
  }

  async peers(wanted, secrets) {
    const existing = new Map((await this.list("/api/v1/peers")).map((p) => [p.name, p]));
    for (const { name, endpointUrl, region } of wanted) {
      const peer = existing.get(name);
      if (peer) {
        // The API has no route that changes a peer, and it never returns the key.
        if (peer.endpoint_url.replace(/\/+$/, "") !== endpointUrl.replace(/\/+$/, "")) {
          throw new Error(`peer ${name} is registered with ${peer.endpoint_url}, the values say ${endpointUrl}; unregister it first`);
        }
        this.log(`peer ${name}: unchanged`);
        continue;
      }
      const created = await this.write(`register peer ${name}`, "POST", "/api/v1/peers", {
        name, endpoint_url: endpointUrl, region: region || null, api_key: secrets[`peer/${name}`],
      });
      if (created) existing.set(name, created);
    }
    return existing;
  }

  async policies(kind, path, updateMethod, wanted) {
    const existing = new Map((await this.list(path)).map((p) => [p.name, p]));
    for (const want of wanted) {
      const have = existing.get(want.name);
      if (!have) {
        await this.write(`create ${kind} ${want.name}`, "POST", path, want);
        continue;
      }
      const changes = changedFields(want, have);
      if (changes.includes("policy_type")) throw new Error(`${kind} ${want.name}: policy_type cannot be changed on an existing policy`);
      if (changes.length === 0) this.log(`${kind} ${want.name}: unchanged`);
      else {
        await this.write(`update ${kind} ${want.name}: ${changes.join(", ")}`, updateMethod, `${path}/${have.id}`,
          Object.fromEntries(changes.map((k) => [k, want[k]])));
      }
    }
  }

  async ids(keys) {
    return Promise.all(keys.map(async (key) => (await this.repository(key)).id));
  }

  async syncPolicies(wanted, peers) {
    const bodies = [];
    for (const { repositories, peers: names, ...policy } of wanted) {
      if (repositories) policy.repo_selector = { ...policy.repo_selector, match_repos: await this.ids(repositories) };
      if (names) {
        const match = names.map((name) => {
          const peer = peers.get(name);
          if (!peer) throw new Error(`sync policy ${policy.name}: peer ${name} is not registered${this.dryRun ? " (a dry run does not register it)" : ""}`);
          return peer.id;
        });
        policy.peer_selector = { ...policy.peer_selector, match_peers: match };
      }
      bodies.push(policy);
    }
    await this.policies("sync policy", "/api/v1/sync-policies", "PUT", bodies);
  }

  async lifecyclePolicies(wanted) {
    const bodies = [];
    for (const { repositories, ...policy } of wanted) {
      if (repositories) policy.repository_ids = await this.ids(repositories);
      bodies.push(policy);
    }
    await this.policies("lifecycle policy", "/api/v1/admin/lifecycle", "PATCH", bodies);
  }

  async run(settings, document, secrets) {
    const upstream = Object.fromEntries(Object.entries(secrets).filter(([name]) => !name.startsWith("peer/")));
    if (document) await this.importRepositories(document, upstream);
    let connectorsWritten = false;
    for (const connector of settings.dockerConnectors ?? []) {
      if (await this.dockerConnector(connector)) connectorsWritten = true;
    }
    // Writing a group's connector renumbers its members, so put the priorities back.
    if (connectorsWritten && document) await this.importRepositories(document, upstream);
    const { groups = [], permissions = [], peers = [], syncPolicies = [], lifecyclePolicies = [] } = settings;
    if (groups.length || permissions.length) await this.permissions(permissions, await this.groups(groups));
    if (peers.length || syncPolicies.length) await this.syncPolicies(syncPolicies, await this.peers(peers, secrets));
    if (lifecyclePolicies.length) await this.lifecyclePolicies(lifecyclePolicies);
  }
}

async function main(env) {
  const settings = JSON.parse(readFileSync(env.PROVISION_SETTINGS, "utf8"));
  const document = env.PROVISION_DOCUMENT ? JSON.parse(readFileSync(env.PROVISION_DOCUMENT, "utf8")) : null;
  const secrets = Object.fromEntries(Object.entries(settings.secretEnv ?? {}).map(([name, variable]) => {
    if (!env[variable]) throw new Error(`the Secret value for ${name} is empty`);
    return [name, env[variable]];
  }));
  const provisioner = new Provisioner({ url: env.ARSENAL_URL, dryRun: settings.dryRun });
  await provisioner.waitUntilReady(settings.readyTimeoutSeconds);
  await provisioner.login({ token: env.ARSENAL_TOKEN, username: env.ARSENAL_USERNAME, password: env.ARSENAL_PASSWORD });
  await provisioner.run(settings, document, secrets);
  console.log(settings.dryRun ? "dry run finished, nothing was written" : "provisioning finished");
}

// A ConfigMap mounts its files as symlinks, and import.meta.url is the real path.
if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  main(process.env).catch((error) => {
    console.error(`provisioning failed: ${error.message}`);
    process.exit(1);
  });
}
