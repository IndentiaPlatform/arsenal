/**
 * Thin fetch wrapper shared by every API module.
 *
 * - Same-origin, cookie session (`credentials: "include"`): the backend sets
 *   httpOnly auth cookies on native login.
 * - `X-Requested-With` on every call: the backend's CSRF signal for
 *   cookie-authenticated requests.
 * - Non-2xx answers become an {@link ApiError}, with the message taken from the
 *   `{"errors":[{"status","message"}]}` envelope the public surface returns.
 */

export type ErrorEnvelope = { errors?: { status?: number; message?: string }[] };
/** Copy and move answer `{"messages":[{"level","message"}]}` (REQ-CLI-026..029). */
export type MessagesEnvelope = { messages?: { level?: string; message?: string }[] };

export class ApiError extends Error {
  readonly status: number;
  readonly body: unknown;
  constructor(status: number, message: string, body?: unknown) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.body = body;
  }

  /**
   * The backend has no route for this call (method + path): 501, 405, or a
   * 404 without a body (the router's own answer; a handler's "not found"
   * carries an error envelope).
   */
  get notServed(): boolean {
    if (this.status === 501 || this.status === 405) return true;
    return this.status === 404 && (this.body === undefined || this.body === null || (typeof this.body === "string" && !this.body.trim()));
  }
}

/** Message of a call the backend does not route (see {@link ApiError.notServed}). */
export const NOT_SERVED_MESSAGE = "This server does not offer this function";

export type Query = Record<string, string | number | boolean | undefined | null>;

export type RequestOptions = {
  method?: "GET" | "PUT" | "POST" | "DELETE" | "PATCH";
  query?: Query;
  body?: unknown;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  /** Parse the response as text instead of JSON. */
  text?: boolean;
  /** Do not try a silent session refresh on 401 (auth endpoints themselves). */
  noAuthRetry?: boolean;
};

/**
 * Prefix for every REST call, from `VITE_API_BASE` at build time. Empty by
 * default: the API sits at the origin root next to the bundle. A front proxy
 * that mounts the UI under a sub-path of a shared host (e.g. `/arsenal` on a
 * tenant origin) sets it to that sub-path and strips it before the backend,
 * so the backend surfaces in `API_PREFIXES` (`/artifactory`, `/access`,
 * `/lifecycle`, `/event`, `/evidence`, `/onemodel`, `/router`, `/xray`, `/api`) never
 * collide with the other apps on that host. Read per call so tests can stub it.
 */
export function apiBase(): string {
  return (import.meta.env.VITE_API_BASE ?? "").replace(/\/+$/, "");
}

export function buildUrl(path: string, query?: Query): string {
  const url = path.startsWith("/") ? `${apiBase()}${path}` : path;
  if (!query) return url;
  const params = new URLSearchParams();
  for (const [k, v] of Object.entries(query)) {
    if (v !== undefined && v !== null && v !== "") params.set(k, String(v));
  }
  const qs = params.toString();
  return qs ? `${url}?${qs}` : url;
}

/** Encode each segment of a repository path, keeping the slashes. */
export function encodePath(path: string): string {
  return path
    .split("/")
    .filter((s) => s.length > 0)
    .map(encodeURIComponent)
    .join("/");
}

export function errorMessage(status: number, body: unknown): string {
  if (body && typeof body === "object") {
    const env = body as ErrorEnvelope & MessagesEnvelope & { message?: string; error?: string };
    const first = env.errors?.find((e) => e?.message)?.message;
    if (first) return first;
    const msgs = env.messages?.filter((m) => m?.message) ?? [];
    const msg = (msgs.find((m) => m.level?.toUpperCase() === "ERROR") ?? msgs[0])?.message;
    if (msg) return msg;
    if (typeof env.message === "string") return env.message;
    if (typeof env.error === "string") return env.error;
  }
  if (typeof body === "string" && body.trim()) return body.trim();
  // No route for the method (405) or the path (body-less 404): say so instead of a bare status.
  if (status === 405 || status === 404) return `${NOT_SERVED_MESSAGE} (HTTP ${status})`;
  return `HTTP ${status}`;
}

/**
 * Called once when a request answers 401. Resolves `true` when the session
 * was renewed (the request is then retried once), `false` otherwise. Set by
 * `src/session/session.ts`; auth endpoints opt out via `noAuthRetry`.
 */
type UnauthorizedHandler = () => Promise<boolean>;
let onUnauthorized: UnauthorizedHandler | null = null;
export function setUnauthorizedHandler(fn: UnauthorizedHandler | null) {
  onUnauthorized = fn;
}

export type RawResponse<T> = { data: T; headers: Headers; status: number };

/** Run `call`; when it answers 401 and the session can be renewed, run it once more. */
async function withAuthRetry<T>(call: () => Promise<T>, noAuthRetry?: boolean): Promise<T> {
  try {
    return await call();
  } catch (e) {
    if (!(e instanceof ApiError) || e.status !== 401 || noAuthRetry || !onUnauthorized) throw e;
    if (!(await onUnauthorized())) throw e;
    return call();
  }
}

export async function requestRaw<T>(path: string, opts: RequestOptions = {}): Promise<RawResponse<T>> {
  return withAuthRetry(() => send<T>(path, opts), opts.noAuthRetry);
}

export type UploadOptions = {
  method?: "PUT" | "POST";
  headers?: Record<string, string>;
  /** Called with the share sent so far, 0..1. */
  onProgress?: (fraction: number) => void;
  signal?: AbortSignal;
};

/**
 * Send a file body with upload progress. `fetch` reports no upload progress,
 * so this goes through XMLHttpRequest, with the same headers, cookies, error
 * envelope and silent session refresh as {@link request}. `body: null` sends
 * no body (a checksum deploy).
 */
export function upload<T>(path: string, body: Blob | null, opts: UploadOptions = {}): Promise<RawResponse<T>> {
  return withAuthRetry(
    () =>
      new Promise<RawResponse<T>>((resolve, reject) => {
        const xhr = new XMLHttpRequest();
        xhr.open(opts.method ?? "PUT", buildUrl(path));
        xhr.withCredentials = true;
        xhr.setRequestHeader("Accept", "application/json");
        xhr.setRequestHeader("X-Requested-With", "XMLHttpRequest");
        for (const [k, v] of Object.entries(opts.headers ?? {})) xhr.setRequestHeader(k, v);
        if (opts.onProgress && body) {
          const report = opts.onProgress;
          xhr.upload.onprogress = (e) => {
            if (e.lengthComputable && e.total > 0) report(e.loaded / e.total);
          };
        }
        const abort = () => xhr.abort();
        opts.signal?.addEventListener("abort", abort, { once: true });
        xhr.onabort = () => reject(new DOMException("Aborted", "AbortError"));
        xhr.onerror = () => reject(new TypeError("Network error"));
        xhr.onload = () => {
          opts.signal?.removeEventListener("abort", abort);
          const raw = xhr.responseText;
          let parsed: unknown = raw;
          if (raw) {
            try {
              parsed = JSON.parse(raw);
            } catch {
              parsed = raw;
            }
          }
          const headers = new Headers();
          for (const line of xhr.getAllResponseHeaders().trim().split(/[\r\n]+/)) {
            const at = line.indexOf(":");
            if (at > 0) headers.append(line.slice(0, at).trim(), line.slice(at + 1).trim());
          }
          if (xhr.status < 200 || xhr.status >= 300) {
            reject(new ApiError(xhr.status, errorMessage(xhr.status, parsed), parsed));
            return;
          }
          opts.onProgress?.(1);
          resolve({ data: (raw ? parsed : undefined) as T, headers, status: xhr.status });
        };
        xhr.send(body);
      }),
  );
}

async function send<T>(path: string, opts: RequestOptions): Promise<RawResponse<T>> {
  const headers: Record<string, string> = {
    Accept: opts.text ? "text/plain, */*" : "application/json",
    "X-Requested-With": "XMLHttpRequest",
    ...opts.headers,
  };
  let body: BodyInit | undefined;
  if (opts.body !== undefined) {
    if (opts.body instanceof URLSearchParams || typeof opts.body === "string") {
      body = opts.body;
    } else {
      body = JSON.stringify(opts.body);
      headers["Content-Type"] ??= "application/json";
    }
  }
  const res = await fetch(buildUrl(path, opts.query), {
    method: opts.method ?? "GET",
    credentials: "include",
    headers,
    body,
    signal: opts.signal,
  });
  const raw = await res.text();
  let parsed: unknown = raw;
  // Error bodies are parsed as JSON even for text requests: they carry the `{"errors":[...]}` envelope.
  if ((!opts.text || !res.ok) && raw) {
    try {
      parsed = JSON.parse(raw);
    } catch {
      parsed = raw;
    }
  }
  if (!res.ok) throw new ApiError(res.status, errorMessage(res.status, parsed), parsed);
  return { data: (opts.text ? raw : raw ? parsed : undefined) as T, headers: res.headers, status: res.status };
}

export async function request<T>(path: string, opts: RequestOptions = {}): Promise<T> {
  return (await requestRaw<T>(path, opts)).data;
}

/**
 * A binary answer (an archive) as a `Blob`, with the same headers, cookies,
 * error envelope and silent session refresh as {@link request}.
 */
export function requestBlob(path: string, opts: Omit<RequestOptions, "text"> = {}): Promise<Blob> {
  return withAuthRetry(async () => {
    const headers: Record<string, string> = { Accept: "*/*", "X-Requested-With": "XMLHttpRequest", ...opts.headers };
    let body: string | undefined;
    if (opts.body !== undefined) {
      body = typeof opts.body === "string" ? opts.body : JSON.stringify(opts.body);
      headers["Content-Type"] ??= "application/json";
    }
    const res = await fetch(buildUrl(path, opts.query), { method: opts.method ?? "GET", credentials: "include", headers, body, signal: opts.signal });
    if (!res.ok) {
      const raw = await res.text();
      let parsed: unknown = raw;
      try {
        parsed = raw ? JSON.parse(raw) : raw;
      } catch {
        parsed = raw;
      }
      throw new ApiError(res.status, errorMessage(res.status, parsed), parsed);
    }
    return res.blob();
  }, opts.noAuthRetry);
}
