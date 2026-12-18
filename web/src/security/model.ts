/**
 * Security settings (task 5.7), kept free of React so they can be tested on
 * their own: reading the security descriptor, the lock policy and the basic
 * authentication answer, and the drafts of the two policy forms.
 */
import type { AccessUserLockPolicy, ClassicUserLockPolicy, PasswordExpirationPolicy, PasswordPolicy } from "../api";

/** The switches of the security descriptor this page shows. */
export type SystemSecurity = {
  anonymousAccess?: boolean;
  hideUnauthorized?: boolean;
  buildBasicRead?: boolean;
  /** `SUPPORTED`, `REQUIRED` or `UNSUPPORTED`. */
  encryptionPolicy?: string;
};

const FIELDS: [keyof Omit<SystemSecurity, "encryptionPolicy">, string][] = [
  ["anonymousAccess", "anonAccessEnabled"],
  ["hideUnauthorized", "hideUnauthorizedResources"],
  ["buildBasicRead", "buildGlobalBasicReadAllowed"],
];

const bool = (v: unknown): boolean | undefined => {
  if (typeof v === "boolean") return v;
  if (typeof v === "string" && /^(true|false)$/i.test(v.trim())) return v.trim().toLowerCase() === "true";
  return undefined;
};

/**
 * Reads the descriptor of `GET /artifactory/api/system/security`: XML (with
 * or without a namespace) or JSON with the same names. `undefined` when the
 * answer is neither; an empty object when it names none of the switches.
 */
export function readSystemSecurity(text: string): SystemSecurity | undefined {
  const raw = text.trim();
  if (!raw) return undefined;
  if (raw.startsWith("{")) {
    let json: Record<string, unknown>;
    try {
      json = JSON.parse(raw) as Record<string, unknown>;
    } catch {
      return undefined;
    }
    const out: SystemSecurity = {};
    for (const [key, name] of FIELDS) {
      const v = bool(json[name]);
      if (v !== undefined) out[key] = v;
    }
    const settings = json.passwordSettings as { encryptionPolicy?: unknown } | undefined;
    if (typeof settings?.encryptionPolicy === "string") out.encryptionPolicy = settings.encryptionPolicy.toUpperCase();
    return out;
  }
  const doc = new DOMParser().parseFromString(raw, "application/xml");
  if (doc.getElementsByTagName("parsererror").length > 0 || doc.documentElement?.localName !== "security") return undefined;
  // Direct children only: nested sections may reuse names.
  const child = (parent: Element | undefined, name: string) => Array.from(parent?.children ?? []).find((c) => c.localName === name);
  const root = doc.documentElement;
  const out: SystemSecurity = {};
  for (const [key, name] of FIELDS) {
    const v = bool(child(root, name)?.textContent ?? undefined);
    if (v !== undefined) out[key] = v;
  }
  const policy = child(child(root, "passwordSettings"), "encryptionPolicy")?.textContent?.trim();
  if (policy) out.encryptionPolicy = policy.toUpperCase();
  return out;
}

/** `basic_authentication_enabled` answers a bare boolean or `{"basic_authentication_enabled": …}`. */
export function readBasicAuthentication(raw: unknown): boolean | undefined {
  if (raw && typeof raw === "object") return bool((raw as Record<string, unknown>).basic_authentication_enabled ?? (raw as Record<string, unknown>).enabled);
  return bool(raw);
}

export type LockPolicy = { enabled?: boolean; attempts?: number; source: "access" | "classic" };

/** Both lock policy answers in one shape. */
export function lockPolicyFromAccess(p: AccessUserLockPolicy): LockPolicy {
  // Access names the limit `max_login_attempts`; this backend answers `attempts`/`loginAttempts`.
  const attempts = count(p.max_login_attempts) ?? count(p.attempts) ?? count(p.loginAttempts);
  return { enabled: bool(p.enabled), attempts, source: "access" };
}
export function lockPolicyFromClassic(p: ClassicUserLockPolicy): LockPolicy {
  return { enabled: bool(p.enabled), attempts: count(p.loginAttempts), source: "classic" };
}
const count = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : undefined);

// --- password policy form ---

export const POLICY_FIELDS = ["length", "uppercase", "lowercase", "digit", "special_char"] as const;
export type PolicyField = (typeof POLICY_FIELDS)[number];
export type PolicyDraft = Record<PolicyField, string>;
export const MAX_PASSWORD_LENGTH = 128;

export function policyDraft(p: PasswordPolicy): PolicyDraft {
  const d = {} as PolicyDraft;
  for (const f of POLICY_FIELDS) d[f] = typeof p[f] === "number" ? String(p[f]) : "";
  return d;
}

export type PolicyProblem = "required" | "whole" | "min" | "max" | "classes";

/** Length: a whole number from 1; each class: a whole number from 0; the classes together must fit in the length. */
export function policyProblems(d: PolicyDraft): Partial<Record<PolicyField, PolicyProblem>> {
  const p: Partial<Record<PolicyField, PolicyProblem>> = {};
  for (const f of POLICY_FIELDS) {
    const v = d[f].trim();
    if (!v) p[f] = "required";
    else if (!/^\d+$/.test(v)) p[f] = "whole";
    else if (f === "length" && Number(v) < 1) p[f] = "min";
    else if (Number(v) > MAX_PASSWORD_LENGTH) p[f] = "max";
  }
  if (!p.length) {
    const classes = POLICY_FIELDS.filter((f) => f !== "length");
    if (classes.every((f) => !p[f]) && classes.reduce((n, f) => n + Number(d[f]), 0) > Number(d.length)) p.length = "classes";
  }
  return p;
}

/** The PATCH body: only the fields that changed, or `undefined` when none did. */
export function policyPatch(stored: PasswordPolicy, d: PolicyDraft): PasswordPolicy | undefined {
  const patch: PasswordPolicy = {};
  for (const f of POLICY_FIELDS) {
    const v = d[f].trim();
    if (/^\d+$/.test(v) && Number(v) !== stored[f]) patch[f] = Number(v);
  }
  return Object.keys(patch).length ? patch : undefined;
}

// --- password expiration form ---

export type ExpirationDraft = { enabled: boolean; days: string; notify: boolean };
export const MAX_EXPIRY_DAYS = 999;

export function expirationDraft(p: PasswordExpirationPolicy): ExpirationDraft {
  return {
    enabled: p.enabled === true,
    days: typeof p.passwordMaxAge === "number" ? String(p.passwordMaxAge) : "",
    notify: p.notifyByEmail === true,
  };
}

/** The number of days only counts while expiry is on. */
export function expirationProblem(d: ExpirationDraft): "required" | "range" | undefined {
  if (!d.enabled) return undefined;
  const v = d.days.trim();
  if (!v) return "required";
  if (!/^\d+$/.test(v) || Number(v) < 1 || Number(v) > MAX_EXPIRY_DAYS) return "range";
  return undefined;
}

/** The PUT body: the whole policy; a switched-off policy keeps its stored number of days. */
export function expirationBody(stored: PasswordExpirationPolicy, d: ExpirationDraft): PasswordExpirationPolicy {
  const days = /^\d+$/.test(d.days.trim()) && Number(d.days) > 0 ? Number(d.days) : stored.passwordMaxAge;
  const body: PasswordExpirationPolicy = { enabled: d.enabled, notifyByEmail: d.notify };
  if (typeof days === "number") body.passwordMaxAge = days;
  return body;
}

export function expirationChanged(stored: PasswordExpirationPolicy, d: ExpirationDraft): boolean {
  const s = expirationDraft(stored);
  return s.enabled !== d.enabled || s.notify !== d.notify || (d.enabled && s.days !== d.days.trim());
}
