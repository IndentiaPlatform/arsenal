// Worker runner (PLAN-rest 5.1, out-of-process Deno). The backend spawns one
// `deno run` per execution with a locked-down permission set, writes one JSON
// job to stdin and reads one JSON line prefixed with RESULT_MARK from stdout.
// The worker code never sees `Deno`, timers or the job's raw token.
import { createHash, createHmac, randomBytes } from "node:crypto";

const RESULT_MARK = "\u0000ARSENAL-WORKER-RESULT\u0000";
const D = (globalThis as any).Deno;
const stdout = D.stdout;
const encoder = new TextEncoder();

async function readJob(): Promise<any> {
  const chunks: Uint8Array[] = [];
  for await (const c of D.stdin.readable) chunks.push(c);
  let n = 0;
  for (const c of chunks) n += c.length;
  const all = new Uint8Array(n);
  let o = 0;
  for (const c of chunks) { all.set(c, o); o += c.length; }
  return JSON.parse(new TextDecoder().decode(all));
}

function emit(out: unknown) {
  stdout.writeSync(encoder.encode(RESULT_MARK + JSON.stringify(out) + "\n"));
}

function fmt(a: unknown): string {
  if (typeof a === "string") return a;
  if (a instanceof Error) return a.stack ?? String(a);
  try { return JSON.stringify(a); } catch { return String(a); }
}

const job = await readJob();
const logs: string[] = [];
for (const level of ["log", "info", "warn", "error", "debug", "trace"]) {
  (console as any)[level] = (...args: unknown[]) => {
    logs.push(`[${level}] ${args.map(fmt).join(" ")}`);
  };
}

const HASHES = ["sha256", "sha512"];
const ENCODINGS = ["hex", "base64"];
function checkEnc(enc: string) {
  if (!ENCODINGS.includes(enc)) {
    throw new Error(`Unsupported encoding '${enc}'. Supported: ${ENCODINGS.join(", ")}`);
  }
}
const cryptoApi = {
  hash(alg: string, data: string, enc = "hex") {
    if (!HASHES.includes(alg)) {
      throw new Error(`Unsupported hash algorithm '${alg}'. Supported: ${HASHES.join(", ")}`);
    }
    checkEnc(enc);
    return createHash(alg).update(String(data)).digest(enc as any);
  },
  hmac(alg: string, key: string, data: string, enc = "hex") {
    if (!HASHES.includes(alg)) {
      throw new Error(`Unsupported hmac algorithm '${alg}'. Supported: ${HASHES.join(", ")}`);
    }
    checkEnc(enc);
    return createHmac(alg, String(key)).update(String(data)).digest(enc as any);
  },
  randomBytes(size: number, enc = "hex") {
    if (!Number.isInteger(size) || size <= 0) {
      throw new Error("crypto.randomBytes size must be a positive integer");
    }
    if (size > 4096) throw new Error("crypto.randomBytes size cannot exceed 4096 bytes");
    checkEnc(enc);
    return randomBytes(size).toString(enc as any);
  },
};

const state = new Map<string, string>(Object.entries(job.state ?? {}));
const stateApi = {
  get: (k: string) => (state.has(k) ? state.get(k) : undefined),
  set: (k: string, v: unknown) => { state.set(String(k), String(v)); },
  has: (k: string) => state.has(k),
  delete: (k: string) => state.delete(k),
  clear: () => state.clear(),
  getAll: () => Object.fromEntries(state),
};
const kv = (o: Record<string, string>) => ({
  get: (k: string) => (Object.hasOwn(o, k) ? o[k] : undefined),
  has: (k: string) => Object.hasOwn(o, k),
  keys: () => Object.keys(o),
});

// Every client call is tracked: a promise still pending when the worker
// returns was not awaited, which fails the run.
let pending = 0;
const realFetch = globalThis.fetch.bind(globalThis);
function tracked<T>(p: Promise<T>): Promise<T> {
  pending++;
  return p.finally(() => { pending--; });
}
async function doFetch(url: string, init: RequestInit, auth: boolean) {
  const headers = new Headers(init.headers ?? {});
  if (auth && job.platformToken && !headers.has("authorization")) {
    headers.set("authorization", `Bearer ${job.platformToken}`);
  }
  const res = await realFetch(url, { ...init, headers });
  const text = await res.text();
  let data: unknown = text;
  if ((res.headers.get("content-type") ?? "").includes("json")) {
    try { data = JSON.parse(text); } catch { /* keep text */ }
  }
  const h: Record<string, string> = {};
  res.headers.forEach((v, k) => { h[k] = v; });
  if (!res.ok && !auth) {
    const e: any = new Error(`Request failed with status code ${res.status}`);
    e.response = { status: res.status, data, headers: h };
    e.status = res.status;
    throw e;
  }
  return { status: res.status, statusText: res.statusText, data, headers: h };
}
function client(base: (u: string) => string, auth: boolean) {
  const call = (method: string, url: string, body?: unknown, cfg: any = {}) => {
    const init: RequestInit = { method, headers: { ...(cfg.headers ?? {}) } };
    if (body !== undefined) {
      init.body = typeof body === "string" ? body : JSON.stringify(body);
      if (typeof body !== "string") {
        (init.headers as any)["content-type"] ??= "application/json";
      }
    }
    return tracked(doFetch(base(url), init, auth));
  };
  return {
    get: (u: string, c?: any) => call("GET", u, undefined, c),
    delete: (u: string, c?: any) => call("DELETE", u, undefined, c),
    head: (u: string, c?: any) => call("HEAD", u, undefined, c),
    post: (u: string, b?: unknown, c?: any) => call("POST", u, b, c),
    put: (u: string, b?: unknown, c?: any) => call("PUT", u, b, c),
    patch: (u: string, b?: unknown, c?: any) => call("PATCH", u, b, c),
  };
}
const platformBase = String(job.platformUrl ?? "").replace(/\/+$/, "");
const platformHttp = client((u) => (/^https?:\/\//.test(u) ? u : platformBase + (u.startsWith("/") ? u : "/" + u)), true);
const axios = client((u) => u, false);

const deadline = Date.now() + Number(job.limits?.maxExecutionDurationMillis ?? 5000);
const context = {
  clients: { platformHttp, axios },
  platformToken: job.platformToken ?? "",
  baseUrl: platformBase,
  state: stateApi,
  secrets: kv(job.secrets ?? {}),
  properties: kv(job.properties ?? {}),
  crypto: cryptoApi,
  getRemainingExecutionTime: () => Math.max(0, deadline - Date.now()),
  wait: undefined,
};

// The sandbox: no timers, no Deno namespace.
for (const name of ["setTimeout", "setInterval", "clearTimeout", "clearInterval", "setImmediate", "Deno"]) {
  try { delete (globalThis as any)[name]; } catch { /* ignore */ }
}

let out: any;
try {
  const url = "data:application/typescript;base64," + job.codeBase64;
  const mod = await import(url);
  if (typeof mod.default !== "function") {
    throw new Error("The worker must default-export an async function");
  }
  const data = await mod.default(context, job.data ?? {});
  if (pending > 0) {
    throw new Error(
      `${pending} promise(s) were not awaited: every asynchronous call must be awaited before the worker returns`,
    );
  }
  out = { ok: true, data: data === undefined ? null : data, state: Object.fromEntries(state), logs };
} catch (e: any) {
  out = { ok: false, error: String(e?.message ?? e), logs };
}
emit(out);
D.exit(0);
