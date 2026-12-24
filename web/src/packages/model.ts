/**
 * Packages view model. The server's package index (`api/v1/packages/index`)
 * groups the files into packages and versions; this module holds the shapes
 * and the per-version helpers of the pages. Pure functions only.
 */
import type { ItemProperties } from "../api";

export type Coordinates = { name: string; version: string };

/** A stored file of a package version. */
export type PackageFile = {
  /** Repository as listed (a remote's key, not its `-cache`). */
  repo: string;
  /** Repository-relative path of the file. */
  path: string;
  name: string;
  size: number;
  modified?: string;
  props: ItemProperties;
};

export type PackageVersion = {
  version: string;
  files: PackageFile[];
  repos: string[];
  modified?: string;
  size: number;
  /** The version carries a `SKILL.md`. */
  skill: boolean;
};

export type PackageSummary = {
  /** Package type, lowercase (`maven`, `npm`, …), the route segment. */
  type: string;
  /** Package type as the repositories name it, for display. */
  typeLabel: string;
  name: string;
  versions: PackageVersion[];
  latest: string;
  repos: string[];
  modified?: string;
  skill: boolean;
};

const MAVEN_LIKE = new Set(["maven", "gradle", "ivy", "sbt"]);
export const isMavenLike = (type: string) => MAVEN_LIKE.has(type.toLowerCase());
const SKILL_FILE = /^skill\.md$/i;
const README_FILE = /^readme(\.(md|markdown|txt|rst))?$/i;

const first = (props: ItemProperties, key: string) => props[key]?.find((v) => v.trim() !== "");

/** Numeric-aware version order: `1.10` after `1.9`, a pre-release (`1.0-rc1`) before its release. */
export function compareVersions(a: string, b: string): number {
  const split = (v: string) => v.split(/[.+]/);
  const pa = split(a);
  const pb = split(b);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const x = pa[i];
    const y = pb[i];
    if (x === undefined) return -1;
    if (y === undefined) return 1;
    const [xn, xr = ""] = x.split(/-(.*)/s);
    const [yn, yr = ""] = y.split(/-(.*)/s);
    const c = xn.localeCompare(yn, undefined, { numeric: true });
    if (c !== 0) return c;
    if (xr !== yr) return !xr ? 1 : !yr ? -1 : xr.localeCompare(yr, undefined, { numeric: true });
  }
  return 0;
}

/** `group:artifact` of a Maven-style package name. */
export function gaOf(name: string): { g: string; a: string } | undefined {
  const at = name.lastIndexOf(":");
  return at > 0 ? { g: name.slice(0, at), a: name.slice(at + 1) } : undefined;
}

export const packageUrl = (type: string, name: string) => `/packages/${encodeURIComponent(type)}/${encodeURIComponent(name)}`;
export const versionUrl = (type: string, name: string, version: string) =>
  `${packageUrl(type, name)}/${encodeURIComponent(version)}`;

/** The file whose text the Overview shows: a readme, else `SKILL.md`. */
export function readmeFile(files: PackageFile[]): PackageFile | undefined {
  return files.find((f) => README_FILE.test(f.name)) ?? files.find((f) => SKILL_FILE.test(f.name));
}
/** The deepest folder all paths share (`""` = repository root). */
export function commonFolder(paths: string[]): string {
  const dirs = paths.map((p) => p.split("/").filter(Boolean).slice(0, -1));
  if (dirs.length === 0) return "";
  const out: string[] = [];
  for (let i = 0; i < dirs[0].length && dirs.every((d) => d[i] === dirs[0][i]); i++) out.push(dirs[0][i]);
  return out.join("/");
}

export const skillFile = (files: PackageFile[]) => files.find((f) => SKILL_FILE.test(f.name));

export type SkillMetadata = { fields: { key: string; value: string }[]; body: string };

/**
 * Front matter of a `SKILL.md` (`---` block of `key: value` lines; a value
 * may be quoted, a list continues on `- item` lines) and the text after it.
 */
export function parseSkill(text: string): SkillMetadata {
  const m = /^\uFEFF?---\r?\n([\s\S]*?)\r?\n---\r?\n?([\s\S]*)$/.exec(text);
  if (!m) return { fields: [], body: text };
  const fields: { key: string; value: string }[] = [];
  for (const line of m[1].split(/\r?\n/)) {
    const item = /^\s+-\s+(.*)$/.exec(line);
    if (item && fields.length) {
      const last = fields[fields.length - 1];
      last.value = [last.value, unquote(item[1])].filter(Boolean).join(", ");
      continue;
    }
    const kv = /^([A-Za-z0-9_.-]+):\s*(.*)$/.exec(line);
    if (kv) fields.push({ key: kv[1], value: unquote(kv[2]) });
  }
  return { fields, body: m[2] };
}
const unquote = (v: string) => v.trim().replace(/^(["'])(.*)\1$/, "$2");

export type VersionBuild = { name: string; number: string; started?: string; ciUrl?: string; files: number };

/** Only http(s) links leave the app. */
export function safeHttpUrl(url: string | undefined): string | undefined {
  if (!url) return undefined;
  try {
    const u = new URL(url);
    return u.protocol === "http:" || u.protocol === "https:" ? u.toString() : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Build runs named on the version's files (`build.name`, `build.number`,
 * `build.timestamp` in ms, `build.url` = the CI server's run page), newest first.
 */
export function versionBuilds(files: PackageFile[]): VersionBuild[] {
  const runs = new Map<string, VersionBuild>();
  for (const f of files) {
    const name = first(f.props, "build.name");
    const number = first(f.props, "build.number");
    if (!name || !number) continue;
    const key = `${name}\u0000${number}`;
    const run = runs.get(key) ?? { name, number, files: 0 };
    runs.set(key, run);
    run.files += 1;
    const ts = Number(first(f.props, "build.timestamp"));
    if (!run.started && Number.isFinite(ts) && ts > 0) run.started = new Date(ts).toISOString();
    run.ciUrl ??= safeHttpUrl(first(f.props, "build.url"));
  }
  return [...runs.values()].sort((a, b) => (b.started ?? "").localeCompare(a.started ?? "") || compareVersions(b.number, a.number));
}
