/**
 * Outbound proxies (task 9.3): the `<proxies>` section of the system
 * configuration descriptor, read from its XML and saved as a YAML merge patch
 * (`proxies: { <key>: {...} | null }`).
 *
 * Descriptor elements read per `<proxy>`: `key`, `host`, `port`, `username`,
 * `password` (only whether one is stored), `ntHost`, `domain`,
 * `redirectedToHosts` (comma separated) and `defaultProxy`.
 */
import type { ProxyConfig, RepositoryConfigurations } from "../api";
import type { MessageKey } from "../i18n/messages";
import { nameProblem, parseDescriptor, type NameProblem } from "./configModel";

const kids = (el: Element | undefined, name: string): Element[] => (el ? Array.from(el.children).filter((c) => c.localName === name) : []);
const text = (el: Element | undefined, name: string) => kids(el, name)[0]?.textContent?.trim() ?? "";

/** Split a host list on commas, spaces and line breaks. */
export const splitHosts = (raw: string): string[] =>
  raw
    .split(/[\s,]+/)
    .map((h) => h.trim())
    .filter(Boolean);

/** The proxies of a descriptor, or `undefined` when the text is not a descriptor. */
export function readProxies(xml: string | undefined): ProxyConfig[] | undefined {
  const root = parseDescriptor(xml);
  if (!root) return undefined;
  return kids(kids(root, "proxies")[0], "proxy").map((p) => {
    const port = Number(text(p, "port"));
    return {
      key: text(p, "key"),
      host: text(p, "host"),
      port: Number.isInteger(port) ? port : 0,
      username: text(p, "username"),
      hasPassword: text(p, "password") !== "",
      ntHost: text(p, "ntHost"),
      domain: text(p, "domain"),
      redirectedToHosts: splitHosts(text(p, "redirectedToHosts")),
      defaultProxy: text(p, "defaultProxy").toLowerCase() === "true",
    };
  });
}

/** The editor's values: all text, so validation can flag what is typed. */
export type ProxyDraft = {
  key: string;
  host: string;
  port: string;
  username: string;
  /** Empty keeps the stored password. */
  password: string;
  ntHost: string;
  domain: string;
  redirectedToHosts: string;
  defaultProxy: boolean;
};

export const proxyDraft = (p?: ProxyConfig): ProxyDraft => ({
  key: p?.key ?? "",
  host: p?.host ?? "",
  port: p ? String(p.port) : "8080",
  username: p?.username ?? "",
  password: "",
  ntHost: p?.ntHost ?? "",
  domain: p?.domain ?? "",
  redirectedToHosts: (p?.redirectedToHosts ?? []).join("\n"),
  defaultProxy: p?.defaultProxy ?? false,
});

/** A host name or IP address: no scheme, path, port or spaces. */
const HOST = /^[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)*$|^\[[0-9A-Fa-f:.]+\]$/;
/** Redirect targets may start with `*.` for every subdomain. */
const REDIRECT_HOST = /^(\*\.)?[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)*$/;

export type ProxyProblems = {
  key?: NameProblem;
  host?: "required" | "invalid";
  port?: "required" | "range";
  password?: "needsUser";
  redirectedToHosts?: "invalid";
};

export function proxyProblems(d: ProxyDraft, takenKeys: string[]): ProxyProblems {
  const out: ProxyProblems = {};
  const key = nameProblem(d.key, takenKeys);
  if (key) out.key = key;
  const host = d.host.trim();
  if (!host) out.host = "required";
  else if (!HOST.test(host)) out.host = "invalid";
  const port = d.port.trim();
  if (!port) out.port = "required";
  else if (!/^\d+$/.test(port) || Number(port) < 1 || Number(port) > 65535) out.port = "range";
  if (d.password !== "" && !d.username.trim()) out.password = "needsUser";
  if (splitHosts(d.redirectedToHosts).some((h) => !REDIRECT_HOST.test(h))) out.redirectedToHosts = "invalid";
  return out;
}
export const proxyInvalid = (p: ProxyProblems) => Object.keys(p).length > 0;

export const PROXY_PROBLEM_KEYS: Record<keyof Omit<ProxyProblems, "key">, Record<string, MessageKey>> = {
  host: { required: "proxies.err.host.required", invalid: "proxies.err.host.invalid" },
  port: { required: "proxies.err.port.required", range: "proxies.err.port.range" },
  password: { needsUser: "proxies.err.password.needsUser" },
  redirectedToHosts: { invalid: "proxies.err.redirect.invalid" },
};

/**
 * Patch that saves `d`. Optional text left empty is removed (`null`); an empty
 * password keeps the stored one unless the username is cleared, which removes
 * both. Making this proxy the default clears the flag on the previous default.
 */
export function proxyPatch(d: ProxyDraft, all: ProxyConfig[]): Record<string, unknown> {
  const key = d.key.trim();
  const opt = (v: string) => (v.trim() ? v.trim() : null);
  const username = opt(d.username);
  const entry: Record<string, unknown> = {
    host: d.host.trim(),
    port: Number(d.port.trim()),
    username,
    ntHost: opt(d.ntHost),
    domain: opt(d.domain),
    redirectedToHosts: splitHosts(d.redirectedToHosts).join(",") || null,
    defaultProxy: d.defaultProxy,
  };
  if (username === null) entry.password = null;
  else if (d.password !== "") entry.password = d.password;
  const proxies: Record<string, unknown> = { [key]: entry };
  if (d.defaultProxy) for (const p of all) if (p.defaultProxy && p.key !== key) proxies[p.key] = { defaultProxy: false };
  return { proxies };
}

export const removeProxyPatch = (key: string) => ({ proxies: { [key]: null } });

/** Repositories (of any class) whose configuration names the proxy, sorted by key. */
export function proxyUsers(configs: RepositoryConfigurations | undefined, key: string): { key: string; rclass: string }[] {
  const out: { key: string; rclass: string }[] = [];
  for (const list of Object.values(configs ?? {})) for (const r of list ?? []) if (r.proxy === key) out.push({ key: r.key, rclass: String(r.rclass).toLowerCase() });
  return out.sort((a, b) => a.key.localeCompare(b.key));
}
