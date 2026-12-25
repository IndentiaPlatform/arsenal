// The production SPA and real native Auth endpoints run on loopback. A
// disposable TLS issuer signs ID tokens. Only the IdP and SPARQL are fixtures.
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, randomBytes, randomUUID, sign } from "node:crypto";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { chromium, expect } from "@playwright/test";

// --local runs a throwaway registry for manual UI testing. It never uses
// the operator's tenant, storage or credentials. All listeners use loopback.
const local = process.argv.includes("--local");
const binary = resolve(process.env.ARSENAL_NATIVE_BIN ?? "../target/debug/arsenal-indentiadb");
const root = mkdtempSync(join(tmpdir(), "arsenal-identity-"));
const servers = [];
const start = async (server, port = 0) => {
  servers.push(server);
  server.listen(port, "127.0.0.1");
  await once(server, "listening");
  return server.address().port;
};
const json = (response, data) => {
  response.writeHead(200, { "content-type": "application/json" });
  response.end(JSON.stringify(data));
};
async function read(request) {
  let s = "";
  for await (const chunk of request) s += chunk;
  return s;
}
const b64 = (data) => Buffer.from(JSON.stringify(data)).toString("base64url");
const hash = (v, encoding) => createHash("sha256").update(v).digest(encoding);
const openssl = (...args) => execFileSync("openssl", args, { cwd: root, stdio: ["ignore", "ignore", "pipe"] });
let browser;
let app;
let workerTimer;
let workerTask;
try {
  openssl(
    "req",
    "-new",
    "-x509",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-days",
    "1",
    "-subj",
    "/CN=Arsenal test CA",
    "-addext",
    "basicConstraints=critical,CA:TRUE",
    "-keyout",
    "ca.key",
    "-out",
    "ca.crt",
  );
  openssl(
    "req",
    "-new",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-subj",
    "/CN=localhost",
    "-addext",
    "subjectAltName=IP:127.0.0.1,DNS:localhost",
    "-addext",
    "basicConstraints=critical,CA:FALSE",
    "-addext",
    "extendedKeyUsage=serverAuth",
    "-addext",
    "keyUsage=critical,digitalSignature,keyEncipherment",
    "-keyout",
    "server.key",
    "-out",
    "server.csr",
  );
  openssl(
    "x509",
    "-req",
    "-in",
    "server.csr",
    "-CA",
    "ca.crt",
    "-CAkey",
    "ca.key",
    "-CAcreateserial",
    "-days",
    "1",
    "-copy_extensions",
    "copy",
    "-out",
    "server.crt",
  );
  const tls = { cert: readFileSync(join(root, "server.crt")), key: readFileSync(join(root, "server.key")) };
  const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = { ...publicKey.export({ format: "jwk" }), use: "sig", kid: "test", alg: "RS256" };
  let principal = local ? "admin-id" : "user-id";
  let tokenError = "";
  const codes = new Map();
  let provider, host, backend;
  async function issue(req, res) {
    const url = new URL(req.url, provider);
    if (url.pathname.endsWith("/.well-known/openid-configuration"))
      return json(res, {
        issuer: provider,
        authorization_endpoint: provider + "/authorize",
        token_endpoint: provider + "/token",
        jwks_uri: provider + "/keys",
        response_types_supported: ["code"],
        subject_types_supported: ["public"],
        id_token_signing_alg_values_supported: ["RS256"],
      });
    if (url.pathname.endsWith("/keys")) return json(res, { keys: [jwk] });
    if (url.pathname.endsWith("/authorize")) {
      const q = url.searchParams;
      assert.equal(q.get("client_id"), "registry");
      assert.equal(q.get("redirect_uri"), host + "/api/v1/auth/sso/oidc/callback");
      assert.equal(q.get("code_challenge_method"), "S256");
      assert(q.get("nonce") && q.get("state"));
      const code = randomUUID();
      if (codes.size >= 256) codes.delete(codes.keys().next().value);
      codes.set(code, q);
      res.writeHead(302, {
        location:
          q.get("redirect_uri") +
          "?" +
          new URLSearchParams({ code, state: tokenError === "state" ? randomUUID() : q.get("state"), iss: provider }),
      });
      return res.end();
    }
    if (url.pathname.endsWith("/token")) {
      const body = new URLSearchParams(await read(req));
      if (provider.endsWith("/realms/dev")) {
        assert.equal(body.get("client_id"), "registry");
        assert(!req.headers.authorization);
      } else assert(req.headers.authorization?.startsWith("Basic "));
      const q = codes.get(body.get("code"));
      assert(q);
      codes.delete(body.get("code"));
      assert.equal(hash(body.get("code_verifier"), "base64url"), q.get("code_challenge"));
      assert.equal(body.get("redirect_uri"), q.get("redirect_uri"));
      const now = Math.floor(Date.now() / 1000);
      const payload = {
        iss: provider,
        sub: principal,
        preferred_username: "admin",
        email: "admin@example.test",
        aud: "registry",
        iat: now,
        exp: now + 60,
        nonce: q.get("nonce"),
      };
      if (tokenError === "nonce") payload.nonce = randomUUID();
      if (tokenError === "audience") payload.aud = "other";
      if (tokenError === "expiry") payload.exp = now - 60;
      const message = b64({ alg: "RS256", typ: "JWT", kid: "test" }) + "." + b64(payload);
      const signature = sign("RSA-SHA256", Buffer.from(message), privateKey);
      if (tokenError === "signature") signature[0] ^= 1;
      return json(res, {
        access_token: randomUUID(),
        token_type: "Bearer",
        id_token: message + "." + signature.toString("base64url"),
      });
    }
    res.writeHead(404);
    res.end();
  }
  function issueRequest(req, res) {
    issue(req, res).catch((e) => {
      if (!local) console.error(e.message);
      res.writeHead(400);
      res.end();
    });
  }
  const sessionRows = new Map();
  const db = http.createServer(async (req, res) => {
    const query = await read(req);
    const key = query.match(/sessions\/([a-f0-9]{64})>/)?.[1];
    if (req.url === "/update") {
      if (key && query.includes("INSERT DATA")) {
        const value = query.match(/a:session (.+) ; a:expires (\d+)/);
        sessionRows.set(key, { s: { value: JSON.parse(value[1]) }, e: { value: value[2] } });
      }
      if (key && query.includes("DELETE")) sessionRows.delete(key);
      return json(res, { success: true, affected_triples: 2 });
    }
    const admin = query.includes("/accounts/" + hash("operator", "hex"));
    const account = { key: admin ? "operator" : "reader", version: "one", data: { active: true, admin, grants: [] } };
    const bindings =
      admin || query.includes("/accounts/" + hash("reader", "hex"))
        ? [{ v: { value: JSON.stringify(account) } }]
        : sessionRows.has(key)
          ? [sessionRows.get(key)]
          : [];
    return json(res, { results: { bindings } });
  });
  const tenant = local ? "local-" + randomUUID() : "test";
  const dbURL = local ? new URL(process.env.ARSENAL_TEST_DB) : new URL("http://127.0.0.1:" + (await start(db)));
  assert(
    dbURL.protocol === "http:" && dbURL.hostname === "127.0.0.1" && dbURL.href === dbURL.origin + "/",
    "Use a disposable IndentiaDB loopback instance",
  );
  const registry = { ARSENAL_TENANT: tenant, INDENTIADB_URL: dbURL.origin };
  if (local) {
    const { IndentiaDB } = await import("../../registry/indentiadb.mjs");
    const { account } = await import("../../registry/state.mjs");
    const { modelSource } = await import("../../registry/testdata/model-source.mjs");
    const key = () => randomBytes(32).toString("base64url");
    const database = new IndentiaDB(registry);
    await account(database, "operator", { action: "admin" }, key());
    const { upload, decide } = await import("../../registry/objects.mjs");
    const { publish } = await import("../../registry/graph.mjs");
    const { work } = await import("../../registry/jobs.mjs");
    const { Readable } = await import("node:stream");
    const inventory = readFileSync(new URL("../../registry/example.json", import.meta.url));
    const digest = hash(inventory, "hex");
    const context = { db: database, storage: root };
    await upload(
      context,
      "inventory",
      "example.json",
      Readable.from([inventory]),
      digest,
      inventory.length,
      async () => true,
    );
    await decide(context, "inventory", "example.json", digest, "released");
    await publish(database, JSON.parse(inventory.toString("utf8")));
    // This worker only consumes the new, isolated loopback tenant.
    workerTimer = setInterval(() => {
      if (!workerTask)
        workerTask = work(database, { storage: root })
          .catch(() => console.error("Local worker could not read the queue"))
          .finally(() => {
            workerTask = undefined;
          });
    }, 1200);
    const token = key();
    const source = await modelSource(token);
    servers.push(source.server);
    registry.ARSENAL_MODEL_SOURCES = JSON.stringify([
      { name: "LOCAL_TEST", endpoint: source.url, authenticated: true },
    ]);
    registry.ARSENAL_MODEL_TOKEN_LOCAL_TEST = token;
  }
  const issuerPort = local ? null : await start(https.createServer(tls, issueRequest));
  const front = https.createServer(tls, (req, res) => {
    const { pathname } = new URL(req.url, host);
    if (!backend || req.headers.host !== new URL(host).host) {
      res.writeHead(403);
      res.end();
      return;
    }
    if (local && pathname.startsWith("/realms/dev/")) return issueRequest(req, res);
    if (/^\/(api|v2|artifactory|huggingface)\//.test(pathname)) {
      const proxy = http.request(backend + req.url, { method: req.method, headers: req.headers }, (reply) => {
        res.writeHead(reply.statusCode, reply.headers);
        reply.pipe(res);
      });
      proxy.on("error", () => {
        res.writeHead(502);
        res.end();
      });
      req.pipe(proxy);
      return;
    }
    if (/^\/assets\/[\w.-]+\.(js|css|svg)$/.test(pathname)) {
      res.writeHead(200, {
        "content-type": pathname.endsWith(".js")
          ? "text/javascript"
          : pathname.endsWith(".css")
            ? "text/css"
            : "image/svg+xml",
      });
      return res.end(readFileSync("dist" + pathname));
    }
    res.writeHead(200, { "content-type": "text/html" });
    res.end(readFileSync("dist/index.html"));
  });
  host =
    (local ? "https://127.0.0.1:" : "https://localhost:") +
    (await start(front, local ? Number(process.env.LOCAL_UI_PORT ?? 15248) : 0));
  if (!local) browser = await chromium.launch({ channel: process.env.E2E_BROWSER_CHANNEL });
  for (const name of local ? ["Local demo"] : ["Keycloak", "ZITADEL"]) {
    provider = local
      ? host + "/realms/dev"
      : "https://127.0.0.1:" + issuerPort + (name === "Keycloak" ? "/realms/dev" : "");
    const client = local || name === "Keycloak" ? { OIDC_PKCE_ENABLED: "true" } : { OIDC_CLIENT_SECRET: randomUUID() };
    app = spawn(binary, [], {
      env: {
        ...registry,
        ARSENAL_PORT: "0",
        ARSENAL_BLOB_ROOT: root,
        AK_EXTERNAL_URL: host,
        OIDC_NAME: name,
        OIDC_ISSUER: provider,
        OIDC_CLIENT_ID: "registry",
        ...client,
        ARSENAL_OIDC_CA_FILE: join(root, "ca.crt"),
        ARSENAL_OIDC_BINDINGS: JSON.stringify({ [provider]: { "user-id": "reader", "admin-id": "operator" } }),
      },
    });
    backend = undefined;
    for await (const line of createInterface({ input: app.stderr })) {
      backend = line.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
      if (backend) break;
      console.error(line);
    }
    assert(backend);
    if (local) {
      console.log("Local demo ready", host, "– Model hub: test-user/tiny @ main");
      await new Promise((resolve) => {
        process.once("SIGINT", resolve);
        process.once("SIGTERM", resolve);
        app.once("exit", resolve);
      });
      break;
    }
    for (const mode of ["success", "admin", "state", "account", "audience", "signature", "nonce", "expiry"]) {
      principal = mode === "account" ? "unknown" : mode === "admin" ? "admin-id" : "user-id";
      tokenError = mode;
      const page = await browser.newPage({ ignoreHTTPSErrors: true, locale: "en-US" });
      page.setDefaultTimeout(7500);
      page.on("pageerror", (error) => console.error(error.message));
      page.on("response", (r) => {
        if (r.status() >= 400 && ![401, 403].includes(r.status())) console.error(new URL(r.url()).pathname, r.status());
      });
      await page.goto(host + "/");
      await page.getByRole("button", { name: "Sign in with " + name, exact: true }).click();
      if (mode === "success" || mode === "admin") {
        await expect(page.getByRole("heading", { name: "Artifacts", exact: true })).toBeVisible();
        const user = await page.evaluate(() => fetch("/api/v1/auth/me").then((r) => r.json()));
        assert.equal(user.username, mode === "admin" ? "operator" : "reader");
        assert.equal(user.is_admin, mode === "admin");
        assert.equal(user.runtime, "indentiadb");
        assert(
          (await page.context().cookies()).some((c) => c.name === "__Host-arsenal-session" && c.httpOnly && c.secure),
        );
        assert.equal(page.url(), host + "/");
        await page.reload();
        await expect(page.getByRole("heading", { name: "Find a file" })).toBeVisible();
        const hub = page.getByRole("button", { name: "Model hub", exact: true });
        if (mode === "admin") {
          await hub.click();
          await expect(page.getByText("Configure ARSENAL_MODEL_SOURCES to enable imports.")).toBeVisible();
          await page.getByRole("button", { name: "Identity providers", exact: true }).click();
          await expect(page.getByText(name + " · Configured")).toBeVisible();
        } else {
          await expect(hub).toHaveCount(0);
          await page.getByRole("button", { name: "Model catalog", exact: true }).click();
          await expect(page.getByText("No readable repositories")).toBeVisible();
          await expect(page.locator("#model-source")).toHaveCount(0);
          await page.goto(host + "/admin/jobs");
          await expect(page.getByRole("heading", { name: "Unavailable on this server" })).toBeVisible();
        }
        await page.getByRole("button", { name: "User menu" }).click();
        await page.getByText("Sign out", { exact: true }).click();
        await expect(page.getByLabel("Username")).toBeVisible();
      } else {
        await expect(page.getByRole("alert")).toContainText("SSO sign-in failed");
        assert.equal(await page.evaluate(() => fetch("/api/v1/auth/me").then((r) => r.status)), 401);
      }
      await page.close();
      console.log(name, mode, "ok");
    }
    const exit = once(app, "exit");
    app.kill();
    await exit;
    assert.equal(sessionRows.size, 0);
  }
} finally {
  clearInterval(workerTimer);
  await workerTask;
  await browser?.close();
  if (app?.exitCode === null && app?.signalCode === null) app.kill();
  for (const server of servers) {
    server.closeAllConnections();
    server.close();
  }
  rmSync(root, { recursive: true, force: true });
}
