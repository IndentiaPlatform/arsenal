/**
 * Repository editor (tasks 3.2 and 3.3): package types, defaults of a new
 * local, remote or virtual repository, field rules per class and package
 * type, validation, the update diff, the reindex path of a package type and
 * the member rules of virtual repositories.
 */
import type { RepoClass, RepositoryConfig, RepositorySummary } from "../api/types";

/** Package types offered in step 1 of the create wizard, in display order. */
export const PACKAGE_TYPES: { id: string; label: string }[] = [
  { id: "maven", label: "Maven" },
  { id: "gradle", label: "Gradle" },
  { id: "npm", label: "npm" },
  { id: "pypi", label: "PyPI" },
  { id: "docker", label: "Docker / OCI" },
  { id: "helm", label: "Helm" },
  { id: "go", label: "Go" },
  { id: "cargo", label: "Cargo" },
  { id: "nuget", label: "NuGet" },
  { id: "terraform", label: "Terraform" },
  { id: "debian", label: "Debian" },
  { id: "rpm", label: "RPM" },
  { id: "conda", label: "Conda" },
  { id: "cran", label: "CRAN" },
  { id: "gems", label: "RubyGems" },
  { id: "conan", label: "Conan" },
  { id: "ansible", label: "Ansible" },
  { id: "chef", label: "Chef" },
  { id: "generic", label: "Generic" },
];

export const packageLabel = (id: string) => PACKAGE_TYPES.find((p) => p.id === id.toLowerCase())?.label ?? id;

/** Classes this editor handles (federated since task 3.5). */
export type EditableClass = "local" | "remote" | "virtual" | "federated";
export const EDITABLE: EditableClass[] = ["local", "remote", "virtual", "federated"];
/** Local and federated repositories store what is deployed to them. */
export const isStored = (rclass: string) => rclass === "local" || rclass === "federated";
export const isEditable = (c: string | undefined): c is EditableClass => (EDITABLE as string[]).includes(c ?? "");

export const LAYOUTS = [
  "maven-2-default",
  "maven-1-default",
  "gradle-default",
  "ivy-default",
  "sbt-default",
  "npm-default",
  "nuget-default",
  "go-default",
  "bower-default",
  "simple-default",
];

const DEFAULT_LAYOUT: Record<string, string> = {
  maven: "maven-2-default",
  gradle: "gradle-default",
  npm: "npm-default",
  nuget: "nuget-default",
  go: "go-default",
};
export const defaultLayout = (packageType: string) => DEFAULT_LAYOUT[packageType.toLowerCase()] ?? "simple-default";

export const isMavenLike = (packageType: string) => ["maven", "gradle"].includes(packageType.toLowerCase());
/** Package types whose virtual repositories can rewrite external (git/http) dependencies. */
export const hasExternalDependencies = (packageType: string) => ["npm", "bower"].includes(packageType.toLowerCase());

/** `pomRepositoryReferencesCleanupPolicy` values of a Maven virtual (REQ-MAVEN-003). */
export const POM_CLEANUP = ["discard_active_reference", "discard_any_reference", "nothing"] as const;

/** Remote cache and timeout settings, all whole numbers. */
export const REMOTE_NUMBERS = [
  "retrievalCachePeriodSecs",
  "missedRetrievalCachePeriodSecs",
  "assumedOfflinePeriodSecs",
  "socketTimeoutMillis",
] as const;

/** A new virtual repository: no members, no deployment target (REQ-REPOS-003). */
function newVirtual(packageType: string): RepositoryConfig {
  const base: RepositoryConfig = {
    key: "",
    rclass: "virtual",
    packageType,
    description: "",
    notes: "",
    includesPattern: "**/*",
    excludesPattern: "",
    repoLayoutRef: defaultLayout(packageType),
    repositories: [],
    defaultDeploymentRepo: "",
    artifactoryRequestsCanRetrieveRemoteArtifacts: false,
    virtualRetrievalCachePeriodSecs: 600,
  };
  if (isMavenLike(packageType)) Object.assign(base, { pomRepositoryReferencesCleanupPolicy: "discard_active_reference", forceMavenAuthentication: false });
  if (hasExternalDependencies(packageType)) Object.assign(base, { externalDependenciesEnabled: false, externalDependenciesPatterns: ["**"] });
  return base;
}

/** A new repository of `rclass` and `packageType` with the server's defaults (REQ-REPOS-001..003). */
export function newConfig(rclass: EditableClass, packageType: string): RepositoryConfig {
  if (rclass === "virtual") return newVirtual(packageType);
  const base: RepositoryConfig = {
    key: "",
    rclass,
    packageType,
    description: "",
    notes: "",
    includesPattern: "**/*",
    excludesPattern: "",
    repoLayoutRef: defaultLayout(packageType),
    blackedOut: false,
    xrayIndex: false,
    downloadRedirect: false,
    cdnRedirect: false,
  };
  if (isMavenLike(packageType)) Object.assign(base, { handleReleases: true, handleSnapshots: true });
  if (isMavenLike(packageType) && isStored(rclass)) base.maxUniqueSnapshots = 0;
  // A new federated repository has no members yet; the server adds this site's member on create.
  if (rclass === "federated") base.members = [];
  if (packageType === "cargo") base.cargoInternalIndex = false;
  if (rclass === "remote") {
    Object.assign(base, {
      url: "",
      username: "",
      password: "",
      proxy: "",
      offline: false,
      retrievalCachePeriodSecs: 7200,
      missedRetrievalCachePeriodSecs: 1800,
      assumedOfflinePeriodSecs: 300,
      socketTimeoutMillis: 15000,
      storeArtifactsLocally: true,
      hardFail: false,
      blockMismatchingMimeTypes: true,
    });
    if (packageType === "cargo") base.gitRegistryUrl = "";
  }
  return base;
}

/** The stored config with the defaults filled in for fields the server left out (the form shows every field). */
export function withDefaults(config: RepositoryConfig): RepositoryConfig {
  const rclass = isEditable(config.rclass) ? config.rclass : "local";
  const defaults = newConfig(rclass, config.packageType.toLowerCase());
  // The stored password is never shown; an empty field keeps it.
  return rclass === "remote" ? { ...defaults, ...config, password: "" } : { ...defaults, ...config };
}

export type KeyProblem = "required" | "chars" | "length" | "cacheSuffix";

/** REQ-REPOS-007/008: letters, digits, `.`, `_`, `-`, at most 64; a remote key may not end in `-cache`. */
export function keyProblem(key: string, rclass: RepoClass): KeyProblem | undefined {
  if (!key) return "required";
  if (key.length > 64) return "length";
  if (!/^[A-Za-z0-9._-]+$/.test(key)) return "chars";
  if (rclass === "remote" && key.endsWith("-cache")) return "cacheSuffix";
  return undefined;
}

/** REQ-REPOS-009: an absolute http(s) URL. */
export function isHttpUrl(value: string): boolean {
  try {
    const u = new URL(value);
    return (u.protocol === "http:" || u.protocol === "https:") && Boolean(u.host);
  } catch {
    return false;
  }
}

export type NumberField = "maxUniqueSnapshots" | "virtualRetrievalCachePeriodSecs" | (typeof REMOTE_NUMBERS)[number];
export type FieldProblems = Partial<Record<"url" | "gitRegistryUrl" | NumberField, "required" | "url" | "number">> & {
  /** Virtual: a member that is not available (missing or another package type) or that includes this repository. */
  repositories?: "missing" | "cycle";
  /** Virtual: the deployment target is not a local member. */
  defaultDeploymentRepo?: "notMember";
};

const wholeNumber = (v: unknown) => typeof v === "number" && Number.isInteger(v) && v >= 0;

/** Problems of the Basic and Advanced fields (the key is checked on its own). */
export function fieldProblems(c: RepositoryConfig): FieldProblems {
  const out: FieldProblems = {};
  if (c.rclass === "remote") {
    const url = String(c.url ?? "").trim();
    if (!url) out.url = "required";
    else if (!isHttpUrl(url)) out.url = "url";
    for (const f of REMOTE_NUMBERS) if (!wholeNumber(c[f])) out[f] = "number";
    const reg = String(c.gitRegistryUrl ?? "").trim();
    if (reg && !isHttpUrl(reg)) out.gitRegistryUrl = "url";
  }
  if (c.maxUniqueSnapshots !== undefined && !wholeNumber(c.maxUniqueSnapshots)) out.maxUniqueSnapshots = "number";
  if (c.rclass === "virtual") {
    if (!wholeNumber(c.virtualRetrievalCachePeriodSecs)) out.virtualRetrievalCachePeriodSecs = "number";
    const target = String(c.defaultDeploymentRepo ?? "");
    if (target && !(c.repositories ?? []).includes(target)) out.defaultDeploymentRepo = "notMember";
  }
  return out;
}

export const basicInvalid = (p: FieldProblems) => Boolean(p.url || p.gitRegistryUrl || p.repositories || p.defaultDeploymentRepo);
export const advancedInvalid = (p: FieldProblems) =>
  Boolean(p.maxUniqueSnapshots || p.virtualRetrievalCachePeriodSecs || REMOTE_NUMBERS.some((f) => p[f]));

/** The fields of `draft` that differ from `original` (POST sends a partial config, REQ-REPOS-012). */
export function configDiff(original: RepositoryConfig, draft: RepositoryConfig): Partial<RepositoryConfig> {
  const out: Partial<RepositoryConfig> = {};
  for (const [k, v] of Object.entries(draft)) {
    if (k === "key" || k === "rclass" || k === "packageType") continue;
    // An empty password field keeps the stored one.
    if (k === "password" && !v) continue;
    if (JSON.stringify(v) !== JSON.stringify(original[k])) out[k] = v;
  }
  return out;
}

/** The create body: trimmed text fields, no empty credentials or proxy. */
export function createBody(draft: RepositoryConfig): RepositoryConfig {
  const out: RepositoryConfig = { ...draft, key: draft.key.trim() };
  if (typeof out.url === "string") out.url = out.url.trim();
  for (const k of ["username", "password", "proxy", "gitRegistryUrl", "defaultDeploymentRepo"]) if (out[k] === "") delete out[k];
  return out;
}

/**
 * Reindex endpoint of a package type, relative to `/artifactory/api`; `undefined`
 * when the type has none. Debian and CRAN put the key last.
 */
export function reindexPath(packageType: string, key: string): string | undefined {
  const t = packageType.toLowerCase();
  const k = encodeURIComponent(key);
  if (t === "debian") return `deb/reindex/${k}`;
  if (t === "cran") return `cran/reindex/${k}`;
  const keyFirst = ["cargo", "conan", "conda", "gems", "helm", "npm", "nuget", "pypi", "terraform"];
  return keyFirst.includes(t) ? `${t}/${k}/reindex` : undefined;
}

export type EditorTab = "basic" | "federation" | "advanced" | "replications" | "multi-site";
export const tabsFor = (rclass: RepoClass): EditorTab[] =>
  rclass === "virtual"
    ? ["basic", "advanced"]
    : rclass === "federated"
      ? ["basic", "federation", "advanced"]
      : rclass === "remote"
        ? ["basic", "advanced", "replications"]
        : ["basic", "advanced", "replications", "multi-site"];
/** The tab an editor opens on: a federated repository opens on its members. */
export const defaultTab = (rclass: RepoClass): EditorTab => (rclass === "federated" ? "federation" : "basic");

// --- Virtual repository members (task 3.3) ---

export type MemberKind = "local" | "remote" | "virtual" | "federated";

/** A repository that can be a member: its key, class and package type. */
export type Candidate = { key: string; kind: MemberKind; packageType: string; description?: string };

export function toCandidate(r: RepositorySummary): Candidate {
  const kind = r.type.toLowerCase();
  return {
    key: r.key,
    kind: (["local", "remote", "virtual", "federated"].includes(kind) ? kind : "local") as MemberKind,
    packageType: r.packageType.toLowerCase(),
    description: r.description || undefined,
  };
}

/**
 * Members a virtual of `packageType` may include (REQ-REPOS-010): the same
 * package type, any type for `generic`; never the virtual itself.
 */
export function canInclude(virtual: Pick<RepositoryConfig, "key" | "packageType">, c: Candidate): boolean {
  if (c.key === virtual.key) return false;
  const t = virtual.packageType.toLowerCase();
  return t === "generic" || c.packageType === t;
}

/** Locals (and federated, which are local copies) can take deployments. */
export const canDeployTo = (c: Candidate | undefined) => c?.kind === "local" || c?.kind === "federated";

/** Members of each virtual, by key; used to follow nested virtuals. */
export type NestedMembers = Map<string, string[]>;

/** True when `member` is `self` or (through nested virtuals) includes `self` (REQ-REPOS-036, open question 5). */
export function closesCycle(self: string, member: string, nested: NestedMembers): boolean {
  const seen = new Set<string>();
  const walk = (k: string): boolean => {
    if (k === self) return true;
    if (seen.has(k)) return false;
    seen.add(k);
    return (nested.get(k) ?? []).some(walk);
  };
  return walk(member);
}

/**
 * Problem of the member list. `available` are the repositories the virtual
 * may include (`undefined` while they are loading).
 */
export function memberProblem(
  draft: Pick<RepositoryConfig, "key" | "repositories">,
  available: Map<string, Candidate> | undefined,
  nested: NestedMembers,
): FieldProblems["repositories"] {
  const members = draft.repositories ?? [];
  if (available && members.some((k) => !available.has(k))) return "missing";
  const self = draft.key.trim();
  if (self && members.some((k) => closesCycle(self, k, nested))) return "cycle";
  return undefined;
}

export type ResolutionStep = { key: string; kind: MemberKind; via?: string };

/**
 * Effective resolution order (REQ-REPOS-033, -036): nested virtuals are
 * replaced by their members, each repository is searched once, and locals
 * (with remote caches) are searched before remote upstreams; within each
 * group the list order decides.
 */
export function resolutionOrder(members: string[], known: Map<string, Candidate>, nested: NestedMembers): ResolutionStep[] {
  const flat: ResolutionStep[] = [];
  const seen = new Set<string>();
  const visit = (key: string, via: string | undefined, path: Set<string>) => {
    const kind = known.get(key)?.kind ?? "local";
    const inner = nested.get(key);
    if (kind === "virtual" && inner) {
      if (path.has(key)) return;
      const next = new Set(path).add(key);
      for (const m of inner) visit(m, via ?? key, next);
      return;
    }
    if (seen.has(key)) return;
    seen.add(key);
    flat.push({ key, kind, via });
  };
  for (const m of members) visit(m, undefined, new Set());
  // A nested virtual whose members are not known stays in place, after the locals.
  return [...flat.filter((s) => s.kind === "local" || s.kind === "federated"), ...flat.filter((s) => s.kind === "virtual"), ...flat.filter((s) => s.kind === "remote")];
}

/** Move the item at `from` to `to` (both clamped to the list). */
export function move<T>(list: T[], from: number, to: number): T[] {
  const out = [...list];
  if (from < 0 || from >= out.length) return out;
  const [item] = out.splice(from, 1);
  out.splice(Math.max(0, Math.min(to, out.length)), 0, item);
  return out;
}

/** "a, b\n c" → ["a", "b", "c"] (external dependency patterns). */
export const splitPatterns = (text: string) =>
  text
    .split(/[,\n]/)
    .map((p) => p.trim())
    .filter(Boolean);
