/**
 * General settings (task 9.1): the top-level server settings of the system
 * configuration descriptor, read from its XML and saved as a YAML merge
 * patch. The custom base URL has its own call (`PUT …/configuration/baseUrl`).
 *
 * Descriptor elements read: `urlBase`, `serverName`, `dateFormat`,
 * `fileUploadMaxSizeMb`, `offlineMode`, `logo`, `folderDownloadConfig`
 * (`enabled`, `enabledForAnonymous`, `maxDownloadSizeMb`, `maxFiles`,
 * `maxConcurrentRequests`), `trashcanConfig` (`enabled`, `allowPermDeletes`,
 * `retentionPeriodDays`), `systemMessageConfig` (`enabled`, `title`,
 * `titleColor`, `message`, `showOnAllPages`), `loginMessageConfig`
 * (`enabled`, `message`) and `replicationsConfig` (`blockPushReplications`,
 * `blockPullReplications`).
 */
import type { MessageKey } from "../i18n/messages";
import { parseDescriptor } from "./configModel";

export type GeneralSettings = {
  urlBase: string;
  serverName: string;
  dateFormat: string;
  fileUploadMaxSizeMb: number;
  offlineMode: boolean;
  logo: string;
  folderDownload: { enabled: boolean; enabledForAnonymous: boolean; maxDownloadSizeMb: number; maxFiles: number; maxConcurrentRequests: number };
  trashcan: { enabled: boolean; allowPermDeletes: boolean; retentionPeriodDays: number };
  systemMessage: { enabled: boolean; title: string; titleColor: string; message: string; showOnAllPages: boolean };
  loginMessage: { enabled: boolean; message: string };
  replications: { blockPushReplications: boolean; blockPullReplications: boolean };
};

export const GENERAL_DEFAULTS: GeneralSettings = {
  urlBase: "",
  serverName: "",
  dateFormat: "dd-MM-yy HH:mm:ss z",
  fileUploadMaxSizeMb: 100,
  offlineMode: false,
  logo: "",
  folderDownload: { enabled: false, enabledForAnonymous: false, maxDownloadSizeMb: 1024, maxFiles: 5000, maxConcurrentRequests: 10 },
  trashcan: { enabled: true, allowPermDeletes: false, retentionPeriodDays: 14 },
  systemMessage: { enabled: false, title: "", titleColor: "#429F46", message: "", showOnAllPages: false },
  loginMessage: { enabled: false, message: "" },
  replications: { blockPushReplications: false, blockPullReplications: false },
};

const child = (el: Element | undefined, name: string): Element | undefined =>
  el ? Array.from(el.children).find((c) => c.localName === name) : undefined;
const str = (el: Element | undefined, name: string, fallback: string) => {
  const c = child(el, name);
  return c ? (c.textContent ?? "").trim() : fallback;
};
const flag = (el: Element | undefined, name: string, fallback: boolean) => {
  const v = str(el, name, "").toLowerCase();
  return v === "" ? fallback : v === "true";
};
const num = (el: Element | undefined, name: string, fallback: number) => {
  const v = str(el, name, "");
  return /^\d+$/.test(v) ? Number(v) : fallback;
};

/** The general settings of a descriptor; `undefined` when the text is not one. */
export function readGeneral(xml: string | undefined): GeneralSettings | undefined {
  const root = parseDescriptor(xml);
  if (!root) return undefined;
  const d = GENERAL_DEFAULTS;
  const fd = child(root, "folderDownloadConfig");
  const tc = child(root, "trashcanConfig");
  const sm = child(root, "systemMessageConfig");
  const lm = child(root, "loginMessageConfig");
  const rc = child(root, "replicationsConfig");
  return {
    urlBase: str(root, "urlBase", d.urlBase),
    serverName: str(root, "serverName", d.serverName),
    dateFormat: str(root, "dateFormat", "") || d.dateFormat,
    fileUploadMaxSizeMb: num(root, "fileUploadMaxSizeMb", d.fileUploadMaxSizeMb),
    offlineMode: flag(root, "offlineMode", d.offlineMode),
    logo: str(root, "logo", d.logo),
    folderDownload: {
      enabled: flag(fd, "enabled", d.folderDownload.enabled),
      enabledForAnonymous: flag(fd, "enabledForAnonymous", d.folderDownload.enabledForAnonymous),
      maxDownloadSizeMb: num(fd, "maxDownloadSizeMb", d.folderDownload.maxDownloadSizeMb),
      maxFiles: num(fd, "maxFiles", d.folderDownload.maxFiles),
      maxConcurrentRequests: num(fd, "maxConcurrentRequests", d.folderDownload.maxConcurrentRequests),
    },
    trashcan: {
      enabled: flag(tc, "enabled", d.trashcan.enabled),
      allowPermDeletes: flag(tc, "allowPermDeletes", d.trashcan.allowPermDeletes),
      retentionPeriodDays: num(tc, "retentionPeriodDays", d.trashcan.retentionPeriodDays),
    },
    systemMessage: {
      enabled: flag(sm, "enabled", d.systemMessage.enabled),
      title: str(sm, "title", d.systemMessage.title),
      titleColor: str(sm, "titleColor", "") || d.systemMessage.titleColor,
      message: str(sm, "message", d.systemMessage.message),
      showOnAllPages: flag(sm, "showOnAllPages", d.systemMessage.showOnAllPages),
    },
    loginMessage: { enabled: flag(lm, "enabled", d.loginMessage.enabled), message: str(lm, "message", d.loginMessage.message) },
    replications: {
      blockPushReplications: flag(rc, "blockPushReplications", false),
      blockPullReplications: flag(rc, "blockPullReplications", false),
    },
  };
}

// --- the form ---

/** What the form edits: numbers as typed text, so a half-typed value is not lost. */
export type GeneralDraft = Omit<GeneralSettings, "fileUploadMaxSizeMb" | "folderDownload" | "trashcan"> & {
  fileUploadMaxSizeMb: string;
  folderDownload: { enabled: boolean; enabledForAnonymous: boolean; maxDownloadSizeMb: string; maxFiles: string; maxConcurrentRequests: string };
  trashcan: { enabled: boolean; allowPermDeletes: boolean; retentionPeriodDays: string };
};

export function generalDraft(s: GeneralSettings): GeneralDraft {
  return {
    ...structuredClone(s),
    fileUploadMaxSizeMb: String(s.fileUploadMaxSizeMb),
    folderDownload: {
      ...s.folderDownload,
      maxDownloadSizeMb: String(s.folderDownload.maxDownloadSizeMb),
      maxFiles: String(s.folderDownload.maxFiles),
      maxConcurrentRequests: String(s.folderDownload.maxConcurrentRequests),
    },
    trashcan: { ...s.trashcan, retentionPeriodDays: String(s.trashcan.retentionPeriodDays) },
  };
}

export type GeneralProblem = "url" | "required" | "number" | "range" | "color" | "dateFormat" | "logo";
export const GENERAL_PROBLEM_KEYS: Record<GeneralProblem, MessageKey> = {
  url: "general.problem.url",
  required: "general.problem.required",
  number: "general.problem.number",
  range: "general.problem.range",
  color: "general.problem.color",
  dateFormat: "general.problem.dateFormat",
  logo: "general.problem.logo",
};

/** Field paths of the form that can carry a problem. */
export type GeneralField =
  | "urlBase"
  | "serverName"
  | "dateFormat"
  | "fileUploadMaxSizeMb"
  | "logo"
  | "maxDownloadSizeMb"
  | "maxFiles"
  | "maxConcurrentRequests"
  | "retentionPeriodDays"
  | "titleColor"
  | "messageTitle"
  | "loginMessage";

/** Inclusive ranges of the number fields. */
export const RANGES = {
  fileUploadMaxSizeMb: [0, 102400],
  maxDownloadSizeMb: [1, 102400],
  maxFiles: [1, 1000000],
  maxConcurrentRequests: [1, 100],
  retentionPeriodDays: [1, 3650],
} as const satisfies Partial<Record<GeneralField, readonly [number, number]>>;

const numberProblem = (raw: string, [min, max]: readonly [number, number]): GeneralProblem | undefined => {
  const v = raw.trim();
  if (!v) return "required";
  if (!/^\d+$/.test(v)) return "number";
  const n = Number(v);
  return n < min || n > max ? "range" : undefined;
};

export function urlProblem(raw: string): GeneralProblem | undefined {
  const v = raw.trim();
  if (!v) return undefined;
  try {
    const u = new URL(v);
    return (u.protocol === "http:" || u.protocol === "https:") && u.host ? undefined : "url";
  } catch {
    return "url";
  }
}

/** A logo is an http(s) URL or an embedded image (`data:image/…`). */
export function logoProblem(raw: string): GeneralProblem | undefined {
  const v = raw.trim();
  if (!v || /^data:image\/[a-z0-9.+-]+;base64,/i.test(v)) return undefined;
  return urlProblem(v);
}

/** Why each field of `d` cannot be saved; fields of a switched-off section are not checked. */
export function generalProblems(d: GeneralDraft): Partial<Record<GeneralField, GeneralProblem>> {
  const out: Partial<Record<GeneralField, GeneralProblem>> = {};
  const set = (f: GeneralField, p: GeneralProblem | undefined) => {
    if (p) out[f] = p;
  };
  set("urlBase", urlProblem(d.urlBase));
  set("serverName", d.serverName.trim().length > 64 ? "range" : undefined);
  set("dateFormat", !d.dateFormat.trim() ? "required" : dateFormatProblem(d.dateFormat));
  set("fileUploadMaxSizeMb", numberProblem(d.fileUploadMaxSizeMb, RANGES.fileUploadMaxSizeMb));
  set("logo", logoProblem(d.logo) ? "logo" : undefined);
  if (d.folderDownload.enabled) {
    set("maxDownloadSizeMb", numberProblem(d.folderDownload.maxDownloadSizeMb, RANGES.maxDownloadSizeMb));
    set("maxFiles", numberProblem(d.folderDownload.maxFiles, RANGES.maxFiles));
    set("maxConcurrentRequests", numberProblem(d.folderDownload.maxConcurrentRequests, RANGES.maxConcurrentRequests));
  }
  if (d.trashcan.enabled) set("retentionPeriodDays", numberProblem(d.trashcan.retentionPeriodDays, RANGES.retentionPeriodDays));
  if (d.systemMessage.enabled) {
    set("messageTitle", d.systemMessage.title.trim() || d.systemMessage.message.trim() ? undefined : "required");
    set("titleColor", /^#[0-9a-f]{6}$/i.test(d.systemMessage.titleColor.trim()) ? undefined : "color");
  }
  if (d.loginMessage.enabled) set("loginMessage", d.loginMessage.message.trim() ? undefined : "required");
  return out;
}

// --- date format preview ---

const TOKENS = /(yyyy|yy|MMMM|MMM|MM|M|dd|d|HH|H|hh|h|mm|m|ss|s|SSS|a|EEEE|EEE|z|'[^']*')/g;
const LETTERS = /[A-Za-z]/;

/** A date format may only use the known pattern letters; other letters must be quoted (`'at'`). */
export function dateFormatProblem(format: string): GeneralProblem | undefined {
  const rest = format.replace(TOKENS, "");
  return LETTERS.test(rest) || (format.match(/'/g)?.length ?? 0) % 2 === 1 ? "dateFormat" : undefined;
}

const pad = (n: number, w = 2) => String(n).padStart(w, "0");

/** `date` written with a Java-style date pattern, in `locale` for names; `undefined` when the pattern is not valid. */
export function formatDate(format: string, date: Date, locale: string): string | undefined {
  if (!format.trim() || dateFormatProblem(format)) return undefined;
  const name = (opts: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(locale, opts).format(date);
  const zone = () =>
    new Intl.DateTimeFormat(locale, { timeZoneName: "short" }).formatToParts(date).find((p) => p.type === "timeZoneName")?.value ?? "";
  const h12 = date.getHours() % 12 || 12;
  return format.replace(TOKENS, (t) => {
    switch (t) {
      case "yyyy":
        return String(date.getFullYear());
      case "yy":
        return pad(date.getFullYear() % 100);
      case "MMMM":
        return name({ month: "long" });
      case "MMM":
        return name({ month: "short" });
      case "MM":
        return pad(date.getMonth() + 1);
      case "M":
        return String(date.getMonth() + 1);
      case "dd":
        return pad(date.getDate());
      case "d":
        return String(date.getDate());
      case "HH":
        return pad(date.getHours());
      case "H":
        return String(date.getHours());
      case "hh":
        return pad(h12);
      case "h":
        return String(h12);
      case "mm":
        return pad(date.getMinutes());
      case "m":
        return String(date.getMinutes());
      case "ss":
        return pad(date.getSeconds());
      case "s":
        return String(date.getSeconds());
      case "SSS":
        return pad(date.getMilliseconds(), 3);
      case "a":
        return date.getHours() < 12 ? "AM" : "PM";
      case "EEEE":
        return name({ weekday: "long" });
      case "EEE":
        return name({ weekday: "short" });
      case "z":
        return zone();
      default:
        // A quoted literal; '' is a single quote.
        return t.length === 2 ? "'" : t.slice(1, -1);
    }
  });
}

// --- saving ---

const int = (raw: string) => Number(raw.trim());

/** The draft as stored values (only call when it has no problems). */
export function generalValues(d: GeneralDraft): GeneralSettings {
  return {
    ...d,
    urlBase: d.urlBase.trim().replace(/\/+$/, ""),
    serverName: d.serverName.trim(),
    dateFormat: d.dateFormat.trim(),
    logo: d.logo.trim(),
    fileUploadMaxSizeMb: int(d.fileUploadMaxSizeMb),
    folderDownload: {
      ...d.folderDownload,
      maxDownloadSizeMb: int(d.folderDownload.maxDownloadSizeMb),
      maxFiles: int(d.folderDownload.maxFiles),
      maxConcurrentRequests: int(d.folderDownload.maxConcurrentRequests),
    },
    trashcan: { ...d.trashcan, retentionPeriodDays: int(d.trashcan.retentionPeriodDays) },
    systemMessage: { ...d.systemMessage, title: d.systemMessage.title.trim(), titleColor: d.systemMessage.titleColor.trim(), message: d.systemMessage.message.trim() },
    loginMessage: { ...d.loginMessage, message: d.loginMessage.message.trim() },
    replications: { ...d.replications },
  };
}

const SECTIONS = {
  folderDownload: "folderDownloadConfig",
  trashcan: "trashcanConfig",
  systemMessage: "systemMessageConfig",
  loginMessage: "loginMessageConfig",
  replications: "replicationsConfig",
} as const;
const SCALARS = ["serverName", "dateFormat", "fileUploadMaxSizeMb", "offlineMode", "logo"] as const;

/**
 * What to send for `next` against `stored`: the base URL (its own call) when
 * it changed, and a merge patch with only the changed values (none when
 * nothing else changed).
 */
export function generalChanges(stored: GeneralSettings, next: GeneralSettings): { urlBase?: string; patch?: Record<string, unknown> } {
  const patch: Record<string, unknown> = {};
  for (const k of SCALARS) if (stored[k] !== next[k]) patch[k] = next[k];
  for (const [k, el] of Object.entries(SECTIONS) as [keyof typeof SECTIONS, string][]) {
    const a = stored[k] as Record<string, unknown>;
    const b = next[k] as Record<string, unknown>;
    const diff = Object.fromEntries(Object.keys(b).filter((f) => a[f] !== b[f]).map((f) => [f, b[f]]));
    if (Object.keys(diff).length > 0) patch[el] = diff;
  }
  return {
    urlBase: stored.urlBase !== next.urlBase ? next.urlBase : undefined,
    patch: Object.keys(patch).length > 0 ? patch : undefined,
  };
}

/** Largest logo that may be embedded in the configuration. */
export const MAX_LOGO_BYTES = 256 * 1024;
