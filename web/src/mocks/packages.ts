/**
 * The mock backend's package index: the files of the mock storage mapped onto
 * package coordinates by package type and grouped into packages, the rules
 * the server's `api/v1/packages/index` applies (`storage_ext/packages.rs`).
 */
import type { AqlItem, ItemProperties, RecentRelease, RecentReleases, RepositorySummary } from "../api";
import { cacheRepo, repoClass } from "../artifacts/adapter";
import { pypiCoordinates } from "../artifacts/details/packageModel";
import { compareVersions, type Coordinates, type PackageSummary, type PackageVersion } from "../packages/model";
import { wildcardMatcher } from "../search/model";

const MAVEN_LIKE = new Set(["maven", "gradle", "ivy", "sbt"]);
const SKILL_FILE = /^skill\.md$/i;
const first = (props: ItemProperties, key: string) => props[key]?.find((v) => v.trim() !== "");

const CONTAINER = new Set(["docker", "oci", "podman"]);

/** Side files that belong to no version on their own. */
const SIDE_FILE = /(\.(sha1|sha256|sha512|md5|asc)$)|^maven-metadata\.xml/i;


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

/** The repositories an AQL listing covers: non-virtual ones, remotes through their cache. */
export function aqlRepos(repos: RepositorySummary[]): { aqlKey: string; repo: RepositorySummary }[] {
  return repos
    .filter((r) => repoClass(r) !== "virtual")
    .map((r) => ({ aqlKey: repoClass(r) === "remote" ? cacheRepo(r.key) : r.key, repo: r }));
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

export function recentReleases(pkgs: PackageSummary[], limit: number): RecentReleases {
  const packages: RecentRelease[] = [];
  const images: RecentRelease[] = [];
  for (const { type, typeLabel, name, versions } of pkgs) {
    const image = CONTAINER.has(type);
    let newest: RecentRelease | undefined;
    for (const { version, files } of versions) {
      if (image && /^sha256-[a-f0-9]{64}\.(att|sig|sbom)$/i.test(version)) continue;
      for (const { modified, repo } of files) {
        if (modified && (!newest || Date.parse(modified) > Date.parse(newest.modified))) {
          newest = { type, typeLabel, name, version, repo, modified };
        }
      }
    }
    if (newest) (image ? images : packages).push(newest);
  }
  const first = (rows: RecentRelease[]) =>
    rows.sort((a, b) => Date.parse(b.modified) - Date.parse(a.modified)).slice(0, limit);
  return { computedAt: new Date().toISOString(), ageSeconds: 0, refreshing: false, packages: first(packages), images: first(images) };
}

/**
 * One page of `GET api/v1/packages/index` over `pkgs` (the caller's
 * packages): `q`, `type` and `repo` narrow the rows, the choices cover all.
 */
export function packageIndexPage(pkgs: PackageSummary[], params: URLSearchParams) {
  const q = params.get("q")?.trim();
  const match = q ? wildcardMatcher(q) : () => true;
  const type = params.get("type") || undefined;
  const repo = params.get("repo") || undefined;
  const rows = pkgs.filter((p) => match(p.name) && (!type || p.type === type) && (!repo || p.repos.includes(repo)));
  const offset = Math.min(Number(params.get("offset") ?? 0), rows.length);
  const limit = Math.min(Math.max(Number(params.get("limit") ?? 100), 1), 500);
  const types = [...new Map(pkgs.map((p) => [p.type, p.typeLabel])).entries()]
    .map(([type, label]) => ({ type, label }))
    .sort((a, b) => a.label.localeCompare(b.label));
  return {
    computedAt: new Date(0).toISOString(),
    ageSeconds: 0,
    refreshing: false,
    all: pkgs.length,
    total: rows.length,
    offset,
    limit,
    types,
    repositories: [...new Set(pkgs.flatMap((p) => p.repos))].sort(),
    packages: rows.slice(offset, offset + limit).map(({ versions, ...rest }) => ({ ...rest, versionCount: versions.length })),
  };
}
