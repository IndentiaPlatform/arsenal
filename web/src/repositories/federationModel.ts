/**
 * Federated repositories (task 3.5): member URLs, the member on this site,
 * connected deployments, the "member site" rule and the status of a mirror.
 */
import type { FederationMember, RepositoryConfig } from "../api/types";
import { isHttpUrl } from "./editorModel";

const trimSlash = (s: string) => s.replace(/\/+$/, "");
const MARK = "/artifactory/";

/** `<base>/artifactory/<key>` of a member on the site at `base`. */
export const memberUrlFor = (base: string, key: string) => `${trimSlash(base.trim())}${MARK}${key.trim()}`;

/** The site part of a member URL (everything before `/artifactory/<key>`). */
export function baseOf(url: string): string {
  const i = url.toLowerCase().lastIndexOf(MARK);
  return i > 0 ? url.slice(0, i) : trimSlash(url);
}

/** The repository key of a member URL. */
export function memberKey(url: string): string {
  const i = url.toLowerCase().lastIndexOf(MARK);
  return i >= 0 ? trimSlash(url.slice(i + MARK.length)) : "";
}

const same = (a: string, b: string) => trimSlash(a).toLowerCase() === trimSlash(b).toLowerCase();

/** The member on this site (its URL starts with this site's base URL). */
export const isCurrentMember = (url: string, base: string) => same(baseOf(url), base);

export type MemberUrlProblem = "required" | "url" | "path" | "duplicate";

/** A member URL is an absolute http(s) URL of the form `<base>/artifactory/<key>` and not yet a member. */
export function memberUrlProblem(url: string, members: FederationMember[]): MemberUrlProblem | undefined {
  const u = url.trim();
  if (!u) return "required";
  if (!isHttpUrl(u)) return "url";
  const key = memberKey(u);
  if (!key || key.includes("/")) return "path";
  if (members.some((m) => same(m.url, u))) return "duplicate";
  return undefined;
}

/**
 * Deployments this site is connected to: the other sites among the members of
 * the federated repositories known here, without this site, sorted.
 */
export function connectedDeployments(configs: Pick<RepositoryConfig, "members">[], base: string): string[] {
  const out = new Map<string, string>();
  for (const c of configs)
    for (const m of c.members ?? []) {
      const b = trimSlash(baseOf(m.url));
      if (b && !same(b, base)) out.set(b.toLowerCase(), b);
    }
  return [...out.values()].sort((a, b) => a.localeCompare(b));
}

/** On a member site the federation is defined elsewhere: its controls are hidden (read-only members). */
export function isMemberSite(config: Pick<RepositoryConfig, "federationOwner">, base: string): boolean {
  const owner = typeof config.federationOwner === "string" ? config.federationOwner.trim() : "";
  return Boolean(owner) && !same(owner, base);
}

/** Members that were saved before (removing one goes through the server, not the draft). */
export const savedMember = (original: FederationMember[] | undefined, url: string) => (original ?? []).some((m) => same(m.url, url));

export type MirrorTone = "success" | "warning" | "critical" | "neutral" | "info";
export type MirrorState = "healthy" | "lagging" | "failing" | "paused" | "unknown";

/** Status names the server uses, folded into the states the UI shows. */
export function mirrorState(status: string | undefined): MirrorState {
  const s = (status ?? "").toUpperCase();
  if (["HEALTHY", "IN_SYNC", "SYNCED", "OK"].includes(s)) return "healthy";
  if (["LAGGING", "BEHIND", "DELAYED"].includes(s)) return "lagging";
  if (["FAILING", "FAILED", "ERROR", "UNAVAILABLE"].includes(s)) return "failing";
  if (["PAUSED", "DISABLED", "BLOCKED"].includes(s)) return "paused";
  return "unknown";
}

export const MIRROR_TONE: Record<MirrorState, MirrorTone> = {
  healthy: "success",
  lagging: "warning",
  failing: "critical",
  paused: "neutral",
  unknown: "info",
};

/** "4 s", "12 min", "3 h" in the UI's locale; `undefined` stays empty. */
export function formatLag(ms: number | undefined, locale: string): string {
  if (ms === undefined || !Number.isFinite(ms)) return "—";
  const fmt = (n: number, unit: "second" | "minute" | "hour") =>
    new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "short", maximumFractionDigits: 0 }).format(n);
  const s = Math.max(0, ms) / 1000;
  if (s < 60) return fmt(s, "second");
  if (s < 3600) return fmt(s / 60, "minute");
  return fmt(s / 3600, "hour");
}
