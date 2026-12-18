/**
 * Packages view model: an AQL listing of the files in every non-virtual
 * repository, mapped onto package coordinates (name + version) by package
 * type, then grouped into packages and versions. Pure functions only.
 */
import type { AqlItem, ItemProperties, RepositorySummary } from "../api";
import { repoClass, cacheRepo } from "../artifacts/adapter";
import { pypiCoordinates } from "../artifacts/details/packageModel";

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
const CONTAINER = new Set(["docker", "oci", "podman"]);
export const isMavenLike = (type: string) => MAVEN_LIKE.has(type.toLowerCase());

const SKILL_FILE = /^skill\.md$/i;
const README_FILE = /^readme(\.(md|markdown|txt|rst))?$/i;
/** Side files that belong to no version on their own. */
const SIDE_FILE = /(\.(sha1|sha256|sha512|md5|asc)$)|^maven-metadata\.xml/i;

const first = (props: ItemProperties, key: string) => props[key]?.find((v) => v.trim() !== "");

/** Property prefixes that carry `<prefix>.name` / `<prefix>.version`, by package type. */
const NAME_PROPS: Record<string, string[]> = {
  npm: ["npm"],
  helm: ["chart", "helm"],
  conda: ["conda"],
  cran: ["cran"],
  debian: ["deb"],
  rpm: ["rpm.metadata"],
  cargo: ["crate"],
  gems: ["gem"],
  composer: ["composer"],
  nuget: ["nuget"],
};

function fromProps(type: string, props: ItemProperties): Coordinates | undefined {
  for (const p of NAME_PROPS[type] ?? []) {
    const name = first(props, `${p}.name`) ?? first(props, `${p}.id`);
    const version = first(props, `${p}.version`);
    if (name && version) return { name, version };
  }
  return undefined;
}

/** `<name>-<version>.<ext>`, the version starting with a digit. */
function dashed(file: string, ext: RegExp): Coordinates | undefined {
  const stem = file.replace(ext, "");
  if (stem === file) return undefined;
  const m = /^(.+?)-(\d[^-]*(?:-[^-]+)*)$/.exec(stem);
  return m ? { name: m[1], version: m[2] } : undefined;
}

/**
 * Name and version of a file by its repository's package type: the format's
 * own properties when set, else its layout. `undefined` for files that are no
 * package (indexes, checksums, blobs, loose files).
 */
export function coordinatesOf(packageType: string, path: string, props: ItemProperties = {}): Coordinates | undefined {
  const type = packageType.toLowerCase();
  const segs = path.split("/").filter(Boolean);
  const file = segs[segs.length - 1] ?? "";
  const dirs = segs.slice(0, -1);
  if (!file || SIDE_FILE.test(file)) return undefined;

  if (CONTAINER.has(type)) {
    if (file !== "manifest.json" && file !== "list.manifest.json") return undefined;
    const name = first(props, "docker.repoName");
    const tag = first(props, "docker.manifest");
    if (name && tag) return { name, version: tag };
    if (dirs.length < 2 || /^sha256:/.test(dirs[dirs.length - 1])) return undefined;
    return { name: dirs.slice(0, -1).join("/"), version: dirs[dirs.length - 1] };
  }
  const props_ = fromProps(type, props);
  if (props_) return props_;
  if (MAVEN_LIKE.has(type)) {
    if (dirs.length < 3) return undefined;
    const version = dirs[dirs.length - 1];
    const artifact = dirs[dirs.length - 2];
    return { name: `${dirs.slice(0, -2).join(".")}:${artifact}`, version };
  }
  switch (type) {
    case "npm": {
      if (!/\.tgz$/i.test(file)) return undefined;
      const at = dirs.indexOf("-");
      const name = (at >= 0 ? dirs.slice(0, at) : dirs).join("/");
      if (!name) return dashed(file, /\.tgz$/i);
      const base = name.split("/").pop() ?? name;
      const prefix = `${base}-`;
      return file.startsWith(prefix) ? { name, version: file.slice(prefix.length, -4) } : undefined;
    }
    case "pypi":
      return pypiCoordinates(path, props);
    case "helm":
      return dashed(file, /\.tgz$/i);
    case "debian":
    case "cran": {
      const stem = file.replace(/\.(deb|tar\.gz|tgz|zip)$/i, "");
      if (stem === file) return undefined;
      const [name, version] = stem.split("_");
      return name && version ? { name, version } : undefined;
    }
    case "conda": {
      const stem = file.replace(/\.(tar\.bz2|conda)$/i, "");
      if (stem === file) return undefined;
      const parts = stem.split("-");
      return parts.length >= 3 ? { name: parts.slice(0, -2).join("-"), version: parts[parts.length - 2] } : undefined;
    }
    default:
      // Generic layout `<name>/<version>/<file>`, else `<name>-<version>.<ext>` at any depth.
      if (dirs.length >= 2) return { name: dirs.slice(0, -1).join("/"), version: dirs[dirs.length - 1] };
      return dashed(file, /\.(tar\.gz|tgz|zip|tar|jar|gem|crate|nupkg)$/i);
  }
}

const propsOf = (item: AqlItem): ItemProperties => {
  const out: ItemProperties = {};
  for (const p of item.properties ?? []) (out[p.key] ??= []).push(p.value ?? "");
  return out;
};

const later = (a?: string, b?: string) => (!a ? b : !b ? a : a > b ? a : b);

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

/** The repositories an AQL listing covers: non-virtual ones, remotes through their cache. */
export function aqlRepos(repos: RepositorySummary[]): { aqlKey: string; repo: RepositorySummary }[] {
  return repos
    .filter((r) => repoClass(r) !== "virtual")
    .map((r) => ({ aqlKey: repoClass(r) === "remote" ? cacheRepo(r.key) : r.key, repo: r }));
}

/** `items.find` over the given repositories, files only, with what the view shows. */
export function packagesAql(aqlKeys: string[]): string {
  const repos = JSON.stringify({ $or: aqlKeys.map((k) => ({ repo: k })) });
  return `items.find({"type":"file","$and":[${repos}]}).include("repo","path","name","size","modified","property")`;
}

/** Group AQL items into packages, sorted by name; items that are no package are left out. */
export function groupPackages(items: AqlItem[], repos: RepositorySummary[]): PackageSummary[] {
  const byAql = new Map(aqlRepos(repos).map((r) => [r.aqlKey, r.repo]));
  const pkgs = new Map<string, { type: string; typeLabel: string; name: string; versions: Map<string, PackageVersion> }>();
  for (const item of items) {
    const repo = byAql.get(item.repo);
    if (!repo) continue;
    const path = [item.path, item.name].filter((s) => s && s !== ".").join("/");
    const props = propsOf(item);
    const c = coordinatesOf(repo.packageType, path, props);
    if (!c) continue;
    const type = repo.packageType.toLowerCase();
    const key = `${type}\u0000${c.name}`;
    const pkg = pkgs.get(key) ?? { type, typeLabel: repo.packageType, name: c.name, versions: new Map() };
    pkgs.set(key, pkg);
    const v = pkg.versions.get(c.version) ?? { version: c.version, files: [], repos: [], size: 0, skill: false };
    pkg.versions.set(c.version, v);
    v.files.push({ repo: repo.key, path, name: item.name, size: item.size ?? 0, modified: item.modified, props });
    if (!v.repos.includes(repo.key)) v.repos.push(repo.key);
    v.size += item.size ?? 0;
    v.modified = later(v.modified, item.modified);
    v.skill ||= SKILL_FILE.test(item.name);
  }
  return [...pkgs.values()]
    .map((p) => {
      const versions = [...p.versions.values()]
        .map((v) => ({ ...v, repos: v.repos.sort(), files: v.files.sort((a, b) => a.path.localeCompare(b.path)) }))
        .sort((a, b) => compareVersions(b.version, a.version));
      return {
        type: p.type,
        typeLabel: p.typeLabel,
        name: p.name,
        versions,
        latest: versions[0].version,
        repos: [...new Set(versions.flatMap((v) => v.repos))].sort(),
        modified: versions.reduce<string | undefined>((m, v) => later(m, v.modified), undefined),
        skill: versions.some((v) => v.skill),
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name) || a.type.localeCompare(b.type));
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
