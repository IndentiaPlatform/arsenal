/**
 * Webhooks (task 9.2): event domains and types, the editor draft and its
 * checks, conversion to and from a subscription, and the troubleshooting
 * log helpers. Pure functions, unit-tested in `webhooks.test.tsx`.
 */
import type { StatusBadgeVariant } from "@indentia/ui/ops/kpi";
import type { WebhookDelivery, WebhookHandler, WebhookHeader, WebhookMessage, WebhookSubscription } from "../api";

export type WebhookKind = "predefined" | "custom";
export type CriteriaKind = "repositories" | "builds" | "bundles" | "none";

/** Event domains in the order the editor offers them, with their event types. */
export const DOMAINS = {
  artifact: { events: ["deployed", "deleted", "moved", "copied", "cached"], criteria: "repositories" },
  artifact_property: { events: ["added", "deleted"], criteria: "repositories" },
  docker: { events: ["pushed", "deleted", "promoted"], criteria: "repositories" },
  build: { events: ["uploaded", "deleted", "promoted"], criteria: "builds" },
  release_bundle_v2: { events: ["release_bundle_v2_started", "release_bundle_v2_completed", "release_bundle_v2_failed", "release_bundle_v2_deleted"], criteria: "bundles" },
  release_bundle_v2_promotion: { events: ["release_bundle_v2_promotion_started", "release_bundle_v2_promotion_completed", "release_bundle_v2_promotion_failed"], criteria: "bundles" },
  user: { events: ["locked"], criteria: "none" },
} as const satisfies Record<string, { events: readonly string[]; criteria: CriteriaKind }>;

export type WebhookDomain = keyof typeof DOMAINS;
export const DOMAIN_IDS = Object.keys(DOMAINS) as WebhookDomain[];
export const isDomain = (d: unknown): d is WebhookDomain => typeof d === "string" && d in DOMAINS;
export const criteriaOf = (domain: WebhookDomain): CriteriaKind => DOMAINS[domain].criteria;
/** Readable event name: the domain prefix of release bundle events is dropped. */
export const eventLabel = (event: string) => event.replace(/^release_bundle_v2_(promotion_)?/, "");

export const METHODS = ["POST", "PUT", "PATCH", "GET", "DELETE"] as const;

export type SecretRow = { name: string; value: string; /** Already on the server: the value is not shown and is replaced with its own call. */ stored: boolean };

export type WebhookDraft = {
  kind: WebhookKind;
  key: string;
  description: string;
  enabled: boolean;
  url: string;
  proxy: string;
  method: string;
  /** Predefined: new secret ("" keeps the stored one when editing). */
  secret: string;
  signing: boolean;
  headers: WebhookHeader[];
  secrets: SecretRow[];
  payload: string;
  domain: WebhookDomain;
  events: string[];
  anyLocal: boolean;
  anyRemote: boolean;
  anyFederated: boolean;
  repoKeys: string[];
  anyBuild: boolean;
  builds: string[];
  anyBundle: boolean;
  bundles: string[];
  include: string[];
  exclude: string[];
};

export const emptyDraft = (): WebhookDraft => ({
  kind: "predefined",
  key: "",
  description: "",
  enabled: true,
  url: "",
  proxy: "",
  method: "POST",
  secret: "",
  signing: false,
  headers: [],
  secrets: [],
  payload: "",
  domain: "artifact",
  events: [],
  anyLocal: false,
  anyRemote: false,
  anyFederated: false,
  repoKeys: [],
  anyBuild: false,
  builds: [],
  anyBundle: false,
  bundles: [],
  include: [],
  exclude: [],
});

const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((s): s is string => typeof s === "string" && s.trim() !== "") : []);
const headers = (v: unknown): WebhookHeader[] =>
  Array.isArray(v)
    ? v.filter((h): h is WebhookHeader => !!h && typeof h === "object" && typeof (h as WebhookHeader).name === "string").map((h) => ({ name: h.name, value: String(h.value ?? "") }))
    : [];

export const kindOf = (s: WebhookSubscription): WebhookKind => (s.handlers?.[0]?.handler_type === "custom-webhook" ? "custom" : "predefined");

/** The editor draft of a stored subscription. Secrets are never shown. */
export function draftOf(s: WebhookSubscription): WebhookDraft {
  const h = s.handlers?.[0] ?? {};
  const f = s.event_filter ?? {};
  const c = f.criteria ?? {};
  const kind = kindOf(s);
  const domain = isDomain(f.domain) ? f.domain : "artifact";
  return {
    ...emptyDraft(),
    kind,
    key: s.key,
    description: s.description ?? "",
    enabled: s.enabled !== false,
    url: h.url ?? "",
    proxy: h.proxy ?? "",
    method: (h.method ?? "POST").toUpperCase(),
    signing: !!h.use_secret_for_signing,
    headers: headers(kind === "custom" ? h.http_headers : h.custom_http_headers),
    secrets: Array.isArray(h.secrets) ? h.secrets.filter((x) => x && typeof x.name === "string").map((x) => ({ name: x.name, value: "", stored: true })) : [],
    payload: h.payload ?? "",
    domain,
    events: strings(f.event_types),
    anyLocal: !!c.anyLocal,
    anyRemote: !!c.anyRemote,
    anyFederated: !!c.anyFederated,
    repoKeys: strings(c.repoKeys),
    anyBuild: !!c.anyBuild,
    builds: strings(c.selectedBuilds),
    anyBundle: !!c.anyReleaseBundle,
    bundles: strings(c.selectedReleaseBundles),
    include: strings(c.includePatterns),
    exclude: strings(c.excludePatterns),
  };
}

/** Switching the domain keeps only the event types the new domain knows. */
export const withDomain = (d: WebhookDraft, domain: WebhookDomain): WebhookDraft => ({
  ...d,
  domain,
  events: d.events.filter((e) => (DOMAINS[domain].events as readonly string[]).includes(e)),
});

export const toggleEvent = (events: string[], event: string, on: boolean) => (on ? (events.includes(event) ? events : [...events, event]) : events.filter((e) => e !== event));

const cleanHeaders = (list: WebhookHeader[]) => list.filter((h) => h.name.trim()).map((h) => ({ name: h.name.trim(), value: h.value }));

/**
 * The subscription to send. `base` (the stored one) keeps fields the UI does
 * not know; `project` scopes a new webhook. An empty predefined secret is left
 * out so the stored one is kept; stored custom secrets are sent by name only.
 */
export function toSubscription(d: WebhookDraft, base?: WebhookSubscription, project?: string): WebhookSubscription {
  const baseHandler = base?.handlers?.[0] ?? {};
  const criteriaKind = criteriaOf(d.domain);
  const criteria: Record<string, unknown> = {};
  if (criteriaKind === "repositories") {
    Object.assign(criteria, { anyLocal: d.anyLocal, anyRemote: d.anyRemote, anyFederated: d.anyFederated, repoKeys: d.repoKeys });
  } else if (criteriaKind === "builds") {
    Object.assign(criteria, { anyBuild: d.anyBuild, selectedBuilds: d.anyBuild ? [] : d.builds });
  } else if (criteriaKind === "bundles") {
    Object.assign(criteria, { anyReleaseBundle: d.anyBundle, selectedReleaseBundles: d.anyBundle ? [] : d.bundles });
  }
  if (criteriaKind !== "none") Object.assign(criteria, { includePatterns: d.include, excludePatterns: d.exclude });

  const common = { url: d.url.trim(), ...(d.proxy.trim() ? { proxy: d.proxy.trim() } : {}) };
  let handler: WebhookHandler;
  if (d.kind === "custom") {
    const { secret: _s, use_secret_for_signing: _u, custom_http_headers: _c, proxy: _p, ...rest } = baseHandler;
    handler = {
      ...rest,
      ...common,
      handler_type: "custom-webhook",
      method: d.method,
      payload: d.payload,
      http_headers: cleanHeaders(d.headers),
      secrets: d.secrets.filter((s) => s.name.trim()).map((s) => (s.stored ? { name: s.name } : { name: s.name.trim(), value: s.value })),
    };
  } else {
    const { method: _m, payload: _pl, http_headers: _h, secrets: _ss, secret: _s, proxy: _p, ...rest } = baseHandler;
    handler = {
      ...rest,
      ...common,
      handler_type: "webhook",
      ...(d.secret ? { secret: d.secret } : {}),
      use_secret_for_signing: d.signing,
      custom_http_headers: cleanHeaders(d.headers),
    };
  }
  const projectKey = base ? base.project_key : project;
  const { project_key: _pk, ...baseRest } = base ?? { key: "" };
  return {
    ...baseRest,
    key: d.key.trim(),
    description: d.description.trim(),
    enabled: d.enabled,
    ...(projectKey ? { project_key: projectKey } : {}),
    event_filter: { domain: d.domain, event_types: d.events, criteria },
    handlers: [handler],
  };
}

export type DraftField = "key" | "url" | "events" | "criteria" | "headers" | "secrets" | "proxy";
export type DraftProblem = "required" | "invalid" | "taken" | "duplicate" | "none";

export const KEY_PATTERN = /^[A-Za-z][A-Za-z0-9_-]{1,63}$/;
const SECRET_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;
const HEADER_NAME = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/;

export function urlProblem(url: string): DraftProblem | undefined {
  const u = url.trim();
  if (!u) return "required";
  try {
    const parsed = new URL(u);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? undefined : "invalid";
  } catch {
    return "invalid";
  }
}

/** What is wrong with the draft, by field. `existing` are the keys already in use (create only). */
export function draftProblems(d: WebhookDraft, existing: string[] = []): Partial<Record<DraftField, DraftProblem>> {
  const p: Partial<Record<DraftField, DraftProblem>> = {};
  const key = d.key.trim();
  if (!key) p.key = "required";
  else if (!KEY_PATTERN.test(key)) p.key = "invalid";
  else if (existing.some((k) => k.toLowerCase() === key.toLowerCase())) p.key = "taken";
  const url = urlProblem(d.url);
  if (url) p.url = url;
  if (/\s/.test(d.proxy.trim())) p.proxy = "invalid";
  if (d.events.length === 0) p.events = "required";
  const c = criteriaOf(d.domain);
  if (c === "repositories" && !d.anyLocal && !d.anyRemote && !d.anyFederated && d.repoKeys.length === 0) p.criteria = "required";
  if (c === "builds" && !d.anyBuild && d.builds.length === 0) p.criteria = "required";
  if (c === "bundles" && !d.anyBundle && d.bundles.length === 0) p.criteria = "required";
  const named = d.headers.filter((h) => h.name.trim() || h.value.trim());
  if (named.some((h) => !HEADER_NAME.test(h.name.trim()))) p.headers = "invalid";
  else if (new Set(named.map((h) => h.name.trim().toLowerCase())).size !== named.length) p.headers = "duplicate";
  if (d.kind === "custom") {
    const names = d.secrets.map((s) => s.name.trim());
    if (names.some((n) => !SECRET_NAME.test(n)) || d.secrets.some((s) => !s.stored && !s.value)) p.secrets = "invalid";
    else if (new Set(names.map((n) => n.toLowerCase())).size !== names.length) p.secrets = "duplicate";
  }
  return p;
}

/** Problems that keep the Test button off: test needs a target and something to send. */
export const canTest = (p: Partial<Record<DraftField, DraftProblem>>) => !p.url && !p.headers && !p.secrets && !p.proxy;

// --- list ---

export type WebhookRow = {
  key: string;
  description: string;
  project?: string;
  kind: WebhookKind;
  domain: string;
  events: string[];
  url: string;
  enabled: boolean;
};

export function webhookRows(list: WebhookSubscription[], project?: string): WebhookRow[] {
  return list
    .filter((s) => !project || s.project_key === project)
    .map((s) => ({
      key: s.key,
      description: s.description ?? "",
      project: s.project_key || undefined,
      kind: kindOf(s),
      domain: s.event_filter?.domain ?? "",
      events: strings(s.event_filter?.event_types),
      url: s.handlers?.[0]?.url ?? "",
      enabled: s.enabled !== false,
    }))
    .sort((a, b) => a.key.localeCompare(b.key));
}

// --- troubleshooting ---

export type DeliveryStatus = "success" | "failure" | "unknown";
export const deliveryStatus = (e: WebhookDelivery): DeliveryStatus => {
  const s = (e.status ?? "").toLowerCase();
  if (s === "success" || s === "succeeded" || s === "ok") return "success";
  if (s === "failure" || s === "failed" || s === "error") return "failure";
  return "unknown";
};
export const statusVariant = (s: DeliveryStatus): StatusBadgeVariant => (s === "success" ? "success" : s === "failure" ? "critical" : "neutral");

const timeOf = (e: WebhookDelivery) => {
  const t = typeof e.timestamp === "number" ? e.timestamp : Date.parse(e.timestamp ?? "");
  return Number.isFinite(t) ? t : 0;
};

/** A stable id per delivery (the server's, else key + time + position). */
export const deliveryId = (e: WebhookDelivery, i: number) => e.id ?? `${e.subscription_key ?? ""}:${timeOf(e)}:${i}`;

export type DeliveryRow = WebhookDelivery & { rowId: string; key: string; status: DeliveryStatus; time: number };

/** Every delivery, newest first. */
export function deliveryRows(list: WebhookDelivery[], project?: string): DeliveryRow[] {
  return list
    .map((e, i) => ({ ...e, rowId: deliveryId(e, i), key: e.subscription_key ?? "", status: deliveryStatus(e), time: timeOf(e) }))
    .filter((e) => !project || e.project_key === project)
    .sort((a, b) => b.time - a.time);
}

/** The last delivery of each webhook, ordered by webhook. */
export function lastPerWebhook(rows: DeliveryRow[]): DeliveryRow[] {
  const last = new Map<string, DeliveryRow>();
  for (const r of rows) if (!last.has(r.key) || last.get(r.key)!.time < r.time) last.set(r.key, r);
  return [...last.values()].sort((a, b) => a.key.localeCompare(b.key));
}

/** Headers as name/value pairs, from an object or a list. */
export const headerPairs = (h: WebhookMessage["headers"]): WebhookHeader[] =>
  Array.isArray(h) ? headers(h) : h && typeof h === "object" ? Object.entries(h).map(([name, value]) => ({ name, value: String(value) })) : [];

/** A body for display: JSON pretty-printed, anything else as is. */
export function prettyBody(body: unknown): string {
  if (body === undefined || body === null || body === "") return "";
  if (typeof body === "string") {
    try {
      return JSON.stringify(JSON.parse(body), null, 2);
    } catch {
      return body;
    }
  }
  return JSON.stringify(body, null, 2);
}
