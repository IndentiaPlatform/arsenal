/**
 * Access tokens (task 5.4): rows of the token list and the Generate token
 * form, kept free of React so they can be tested on their own.
 */
import type { AccessToken, CreateTokenRequest } from "../api";

export type ScopeKind = "user" | "admin" | "groups" | "role" | "other";

export type TokenScope = { kind: ScopeKind; groups?: string[]; project?: string; role?: string; raw: string };

const APPLIED = "applied-permissions/";

/** Reads a token scope such as `applied-permissions/roles:alpha:developer`. */
export function parseScope(scope: string | undefined): TokenScope {
  const raw = (scope ?? "").trim();
  // A scope may hold several space-separated parts; the applied permissions part decides.
  const part = raw.split(/\s+/).find((p) => p.startsWith(APPLIED)) ?? "";
  const rest = part.slice(APPLIED.length);
  if (!part) return { kind: raw ? "other" : "user", raw };
  if (rest === "user") return { kind: "user", raw };
  if (rest === "admin") return { kind: "admin", raw };
  if (rest.startsWith("groups:")) {
    const groups = rest
      .slice("groups:".length)
      .split(",")
      .map((g) => g.trim().replace(/^"|"$/g, ""))
      .filter(Boolean);
    return { kind: "groups", groups, raw };
  }
  if (rest.startsWith("roles:")) {
    const [project = "", ...role] = rest.slice("roles:".length).split(":");
    return { kind: "role", project, role: role.join(":"), raw };
  }
  return { kind: "other", raw };
}

/** The user (or group) name at the end of a subject like `<service>/users/admin`; otherwise the subject. */
export function subjectName(subject: string): string {
  const m = /\/(?:users|groups)\/([^/]+)$/.exec(subject);
  return m ? m[1] : subject;
}

export type TokenRow = {
  id: string;
  subject: string;
  name: string;
  description: string;
  scope: TokenScope;
  project: string;
  issued?: number;
  expiry?: number;
  lastUsed?: number;
  refreshable: boolean;
};

export function buildTokenRows(tokens: AccessToken[]): TokenRow[] {
  return tokens.map((t) => {
    const scope = parseScope(t.scope);
    return {
      id: t.token_id,
      subject: t.subject,
      name: subjectName(t.subject),
      description: t.description ?? "",
      scope,
      project: scope.project ?? "",
      issued: t.issued_at,
      expiry: t.expiry,
      lastUsed: t.last_used,
      refreshable: t.refreshable === true,
    };
  });
}

/** Partial, case-insensitive match on subject, description, scope, project or id. */
export function matchesToken(row: TokenRow, q: string): boolean {
  const needle = q.trim().toLowerCase();
  if (!needle) return true;
  return [row.subject, row.description, row.scope.raw, row.project, row.id].some((v) => v.toLowerCase().includes(needle));
}

/** Expiry choices of the form; `default` uses the server's default, `never` sends 0. */
export const EXPIRY_CHOICES = ["default", "3600", "86400", "604800", "2592000", "7776000", "31536000", "never"] as const;
export type ExpiryChoice = (typeof EXPIRY_CHOICES)[number];

export type TokenService = "arsenal" | "all";
/** Audience of a token valid for every service. */
export const ALL_SERVICES_AUDIENCE = "*@*";

export type TokenDraft = {
  description: string;
  kind: Exclude<ScopeKind, "other">;
  username: string;
  groups: string;
  project: string;
  role: string;
  service: TokenService;
  expiry: ExpiryChoice;
  refreshable: boolean;
  audience: string;
};

export const emptyTokenDraft = (): TokenDraft => ({
  description: "",
  kind: "user",
  username: "",
  groups: "",
  project: "",
  role: "",
  service: "arsenal",
  expiry: "default",
  refreshable: false,
  audience: "",
});

export type TokenProblems = Partial<Record<"username" | "groups" | "project" | "role", "required" | "invalid">>;

const NAME = /^[^\s/:,]+$/;
const splitList = (s: string) =>
  s
    .split(",")
    .map((x) => x.trim())
    .filter(Boolean);

export function tokenProblems(d: TokenDraft): TokenProblems {
  const p: TokenProblems = {};
  const user = d.username.trim();
  if (d.kind === "user" || d.kind === "admin") {
    if (!user) p.username = "required";
    else if (!NAME.test(user)) p.username = "invalid";
  }
  if (d.kind === "groups") {
    const groups = splitList(d.groups);
    if (groups.length === 0) p.groups = "required";
    else if (groups.some((g) => !NAME.test(g))) p.groups = "invalid";
  }
  if (d.kind === "role") {
    if (!d.project.trim()) p.project = "required";
    else if (!NAME.test(d.project.trim())) p.project = "invalid";
    if (!d.role.trim()) p.role = "required";
  }
  return p;
}

export const hasTokenProblems = (p: TokenProblems) => Object.keys(p).length > 0;

export function scopeOf(d: TokenDraft): string {
  switch (d.kind) {
    case "admin":
      return `${APPLIED}admin`;
    case "groups":
      return `${APPLIED}groups:${splitList(d.groups).join(",")}`;
    case "role":
      return `${APPLIED}roles:${d.project.trim()}:${d.role.trim()}`;
    default:
      return `${APPLIED}user`;
  }
}

/** The `POST /access/api/v1/tokens` body for a draft. */
export function tokenRequest(d: TokenDraft): CreateTokenRequest {
  const body: CreateTokenRequest = { scope: scopeOf(d) };
  const username = d.username.trim();
  if (username) body.username = username;
  const description = d.description.trim();
  if (description) body.description = description;
  if (d.expiry === "never") body.expires_in = 0;
  else if (d.expiry !== "default") body.expires_in = Number(d.expiry);
  if (d.refreshable) body.refreshable = true;
  if (d.kind === "role") body.project_key = d.project.trim();
  const audience = d.audience.trim() || (d.service === "all" ? ALL_SERVICES_AUDIENCE : "");
  if (audience) body.audience = audience;
  return body;
}

/** Largest whole unit for a number of seconds: `[value, unit]`. */
export function durationParts(seconds: number): [number, "years" | "days" | "hours" | "minutes" | "seconds"] {
  const units = [
    ["years", 31_536_000],
    ["days", 86_400],
    ["hours", 3_600],
    ["minutes", 60],
  ] as const;
  for (const [unit, size] of units) if (seconds >= size && seconds % size === 0) return [seconds / size, unit];
  for (const [unit, size] of units) if (seconds >= size) return [Math.round(seconds / size), unit];
  return [seconds, "seconds"];
}
