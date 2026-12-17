/**
 * Mail server settings (task 9.5): the `<mailServer>` section of the system
 * configuration descriptor, read from its XML and saved as a YAML merge patch
 * (`mailServer: {…}`) with only the changed values.
 *
 * Descriptor elements read: `enabled`, `host`, `port`, `username`,
 * `password` (only whether one is stored: the value never reaches the form),
 * `from`, `subjectPrefix`, `artifactoryUrl`, `tls` (STARTTLS) and `ssl`.
 */
import type { MessageKey } from "../i18n/messages";
import { parseDescriptor } from "./configModel";

export type MailSecurity = "none" | "tls" | "ssl";
export const MAIL_SECURITY: MailSecurity[] = ["none", "tls", "ssl"];

export type MailSettings = {
  enabled: boolean;
  host: string;
  port: number;
  username: string;
  /** A password is stored (the descriptor only holds it encrypted). */
  hasPassword: boolean;
  from: string;
  subjectPrefix: string;
  artifactoryUrl: string;
  security: MailSecurity;
};

export const MAIL_DEFAULTS: MailSettings = {
  enabled: false,
  host: "",
  port: 25,
  username: "",
  hasPassword: false,
  from: "",
  subjectPrefix: "[Arsenal]",
  artifactoryUrl: "",
  security: "none",
};

const child = (el: Element | undefined, name: string): Element | undefined =>
  el ? Array.from(el.children).find((c) => c.localName === name) : undefined;
const str = (el: Element | undefined, name: string) => (child(el, name)?.textContent ?? "").trim();

/** The mail settings of a descriptor (defaults when it has none); `undefined` when the text is not one. */
export function readMail(xml: string | undefined): MailSettings | undefined {
  const root = parseDescriptor(xml);
  if (!root) return undefined;
  const m = child(root, "mailServer");
  const d = MAIL_DEFAULTS;
  if (!m) return { ...d };
  const port = str(m, "port");
  const tls = str(m, "tls").toLowerCase() === "true";
  const ssl = str(m, "ssl").toLowerCase() === "true";
  return {
    enabled: str(m, "enabled").toLowerCase() === "true",
    host: str(m, "host"),
    port: /^\d+$/.test(port) ? Number(port) : d.port,
    username: str(m, "username"),
    hasPassword: str(m, "password") !== "",
    from: str(m, "from"),
    subjectPrefix: child(m, "subjectPrefix") ? str(m, "subjectPrefix") : d.subjectPrefix,
    artifactoryUrl: str(m, "artifactoryUrl"),
    // Both set cannot be sent from this form; SSL wins as the stricter one.
    security: ssl ? "ssl" : tls ? "tls" : "none",
  };
}

// --- the form ---

/** What the form edits: the port as typed text; `password` empty keeps the stored one. */
export type MailDraft = Omit<MailSettings, "port" | "hasPassword"> & { port: string; password: string };

export const mailDraft = (s: MailSettings): MailDraft => {
  const { hasPassword: _stored, ...rest } = s;
  return { ...rest, port: String(s.port), password: "" };
};

export type MailField = "host" | "port" | "password" | "from" | "artifactoryUrl";
export type MailProblem = "required" | "host" | "port" | "needsUser" | "email" | "url";
export const MAIL_PROBLEM_KEYS: Record<MailProblem, MessageKey> = {
  required: "mail.problem.required",
  host: "mail.problem.host",
  port: "mail.problem.port",
  needsUser: "mail.problem.needsUser",
  email: "mail.problem.email",
  url: "mail.problem.url",
};

const HOST = /^[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?$|^\[[0-9A-Fa-f:.]+\]$/;
const EMAIL = /^[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+$/;
const URL_RE = /^https?:\/\/[^/\s]+(\/\S*)?$/;

export const emailProblem = (v: string): "required" | "email" | undefined => {
  const s = v.trim();
  if (!s) return "required";
  return EMAIL.test(s) ? undefined : "email";
};

/**
 * Why the draft cannot be saved, per field. A switched-off server is only
 * checked for what is filled in; a switched-on one needs a host.
 */
export function mailProblems(d: MailDraft): Partial<Record<MailField, MailProblem>> {
  const out: Partial<Record<MailField, MailProblem>> = {};
  const host = d.host.trim();
  if (!host) {
    if (d.enabled) out.host = "required";
  } else if (!HOST.test(host)) out.host = "host";
  const port = d.port.trim();
  if (!/^\d+$/.test(port) || Number(port) < 1 || Number(port) > 65535) out.port = "port";
  if (d.password && !d.username.trim()) out.password = "needsUser";
  if (d.from.trim() && !EMAIL.test(d.from.trim())) out.from = "email";
  if (d.artifactoryUrl.trim() && !URL_RE.test(d.artifactoryUrl.trim())) out.artifactoryUrl = "url";
  return out;
}

/**
 * The merge patch for the changes from `stored` to `draft`, or `undefined`
 * when nothing changed. A typed password is sent; clearing the username
 * removes the stored password with it (`null`).
 */
export function mailPatch(stored: MailSettings, d: MailDraft): Record<string, unknown> | undefined {
  const out: Record<string, unknown> = {};
  const set = <K extends string>(k: K, before: unknown, after: unknown) => {
    if (before !== after) out[k] = after;
  };
  set("enabled", stored.enabled, d.enabled);
  set("host", stored.host, d.host.trim());
  set("port", stored.port, Number(d.port.trim()));
  set("username", stored.username, d.username.trim());
  set("from", stored.from, d.from.trim());
  set("subjectPrefix", stored.subjectPrefix, d.subjectPrefix.trim());
  set("artifactoryUrl", stored.artifactoryUrl, d.artifactoryUrl.trim().replace(/\/+$/, ""));
  if (stored.security !== d.security) {
    out.tls = d.security === "tls";
    out.ssl = d.security === "ssl";
  }
  if (!d.username.trim()) {
    if (stored.hasPassword) out.password = null;
  } else if (d.password) out.password = d.password;
  return Object.keys(out).length > 0 ? { mailServer: out } : undefined;
}

/** The usual port for each connection type, offered when the port is still the previous type's usual one. */
export const USUAL_PORT: Record<MailSecurity, string> = { none: "25", tls: "587", ssl: "465" };
