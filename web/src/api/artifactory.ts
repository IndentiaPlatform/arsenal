/** `/artifactory/api/...` — repositories, storage, users, system. */
import { ApiError, encodePath, request, requestRaw, upload, type Query } from "./http";
import type {
  AqlItem,
  PackageIndexPackage,
  PackageIndexPage,
  PackageIndexQuery,
  PackageIndexStamp,
  RecentReleases,
  ArchiveEntryResult,
  DependencyResult,
  AqlResult,
  ArtifactSearchInfo,
  ArtifactSearchResult,
  BuildArtifactsQuery,
  BuildArtifactsResult,
  BuildList,
  CopyMoveResult,
  DeployResult,
  DockerTagList,
  FederationBinaryFailure,
  FederationConnectionStates,
  FederationDeploymentState,
  FederationMirrorLag,
  FederationPriority,
  FederationRepoMonitor,
  FederationRepoState,
  FederationRepoStatus,
  FederationStateSummary,
  FederationUnavailableMirror,
  FileList,
  ItemProperties,
  Page,
  PatternSearchResult,
  PrincipalPermission,
  PypiVersionInfo,
  MultiPushReplication,
  ReplicationBlockState,
  ReplicationConfig,
  ReplicationStatus,
  RepositoryConfig,
  RepositoryConfigurations,
  RepositoryExistence,
  RepositoryExportRequest,
  RepositoryImportRequest,
  RepositoryV3,
  RepoDeleteReport,
  RepositoryListFilter,
  RepositorySummary,
  StorageInfo,
  StorageItem,
  StorageTree,
  StorageStats,
  SystemTask,
  SystemVersion,
  UserSummary,
  VersionQuery,
  VersionsResult,
} from "./types";

const AF = "/artifactory/api";

/** A search that found nothing may answer 404; that is an empty result. */
function emptyOn404<T>(e: unknown): T[] {
  if (e instanceof ApiError && e.status === 404) return [];
  throw e;
}

/** Repository that holds items deleted from local repositories, laid out as `<repo>/<path>`; absent when the trash can is off. */
export const TRASH_REPO = "auto-trashcan";

const itemUrl = (base: string, repo: string, path: string) => {
  const p = encodePath(path);
  return `${AF}/${base}/${encodeURIComponent(repo)}${p ? `/${p}` : ""}`;
};
const storageUrl = (repo: string, path: string) => itemUrl("storage", repo, path);

/** Escape the separators of the `properties=` matrix parameter (`,` `;` `=` `|` `\`). */
const escapeProp = (s: string) => s.replace(/[\\,;=|]/g, (c) => `\\${c}`);

/** `k1=v1,v2;k2=v3`, every key and value escaped. */
export function propertiesParam(props: ItemProperties): string {
  return Object.entries(props)
    .map(([k, vs]) => `${escapeProp(k)}=${vs.map(escapeProp).join(",")}`)
    .join(";");
}

function intHeader(h: Headers, name: string): number | undefined {
  const v = h.get(name);
  if (v === null) return undefined;
  const n = Number.parseInt(v, 10);
  return Number.isFinite(n) ? n : undefined;
}

export const artifactoryPaths = {
  ping: `${AF}/system/ping`,
  /** A stored file, served by the repository itself (`GET /artifactory/{repo}/{path}`). */
  file: (repo: string, path: string) => `/artifactory/${encodeURIComponent(repo)}/${encodePath(path)}`,
  /** A folder as a zip archive (`GET /artifactory/api/archive/download/{repo}/{path}?archiveType=zip`). */
  archive: (repo: string, path: string) => {
    const p = encodePath(path);
    return `${AF}/archive/download/${encodeURIComponent(repo)}${p ? `/${p}` : ""}?archiveType=zip`;
  },
  /** Native directory listing of a repository folder (served outside the app). */
  native: (repo: string, path = "") => {
    const p = encodePath(path);
    return `/artifactory/${encodeURIComponent(repo)}/${p ? `${p}/` : ""}`;
  },
} as const;

/**
 * Matrix parameters that attach properties on deploy (REQ-CLI-010):
 * `;k1=v1,v2;k2=v3`, keys and values percent-encoded, `,` between values.
 */
export function matrixParams(props: ItemProperties): string {
  return Object.entries(props)
    .map(([k, vs]) => `;${encodeURIComponent(k)}=${vs.map(encodeURIComponent).join(",")}`)
    .join("");
}

/** Options of a deploy (`PUT /artifactory/{repo}/{path}`). */
export type DeployOptions = {
  properties?: ItemProperties;
  /** Lowercase hex digests sent as `X-Checksum-Sha1` / `X-Checksum-Sha256`; the server refuses a mismatch (409). */
  checksums?: { sha1?: string; sha256?: string };
  /** Store the entries of a zip archive under the target's folder instead of the archive (REQ-CLI-013). */
  explode?: boolean;
  onProgress?: (fraction: number) => void;
  signal?: AbortSignal;
};

const deployUrl = (repo: string, path: string, props?: ItemProperties) =>
  `${artifactoryPaths.file(repo, path)}${props ? matrixParams(props) : ""}`;

const checksumHeaders = (c: DeployOptions["checksums"]): Record<string, string> => ({
  ...(c?.sha1 ? { "X-Checksum-Sha1": c.sha1 } : {}),
  ...(c?.sha256 ? { "X-Checksum-Sha256": c.sha256 } : {}),
});

/** Options of a copy or move (REQ-CLI-026..028). */
export type TransferOptions = { dry?: boolean; suppressLayouts?: boolean };

function transfer(op: "copy" | "move", repo: string, path: string, toRepo: string, toPath: string, opts: TransferOptions) {
  const to = `/${encodeURIComponent(toRepo)}${encodePath(toPath) ? `/${encodePath(toPath)}` : ""}`;
  return request<CopyMoveResult>(itemUrl(op, repo, path), {
    method: "POST",
    query: { to, dry: opts.dry ? 1 : undefined, suppressLayouts: opts.suppressLayouts ? 1 : undefined },
  }).then((r) => ({ messages: r?.messages ?? [] }));
}

/**
 * `status/stateSummary` answers `{"federationStates":{"HEALTHY":n,…}}` (one
 * counter per federation state); the dashboard reads in-sync, lagging,
 * failing and paused totals. A body already in that form passes through.
 */
export function toStateSummary(body: unknown): FederationStateSummary {
  const states = (body as { federationStates?: Record<string, unknown> } | null)?.federationStates;
  if (!states || typeof states !== "object") return (body ?? {}) as FederationStateSummary;
  const n = (...keys: string[]) => keys.reduce((sum, k) => sum + (Number(states[k]) || 0), 0);
  const inSync = n("HEALTHY");
  const lagging = n("DELAYED", "PENDING_FS", "FULL_SYNC_RUNNING");
  const failing = n("ERROR");
  const paused = n("DISABLED", "READ_ONLY");
  return { inSync, lagging, failing, paused, total: inSync + lagging + failing + paused };
}

/** `status/stateList` answers `{"federations":[…]}`; a bare array passes through. */
export function toStateList(body: unknown): FederationRepoState[] {
  const rows = Array.isArray(body) ? body : (body as { federations?: unknown } | null)?.federations;
  if (!Array.isArray(rows)) return [];
  return rows.map((r: Record<string, unknown>) => ({
    ...r,
    repoKey: String(r.repoKey ?? r.localKey ?? r.key ?? ""),
    status: String(r.status ?? r.state ?? "UNKNOWN"),
  })) as FederationRepoState[];
}

export const artifactory = {
  ping: () => request<string>(artifactoryPaths.ping, { text: true }),
  version: () => request<SystemVersion>(`${AF}/system/version`),
  storageInfo: (signal?: AbortSignal) => request<StorageInfo>(`${AF}/storageinfo`, { signal }),
  /**
   * Files and bytes per repository and folder (the repositories the caller may read; `repo` +
   * `path` answer one folder, its children paged by `offset`). The server answers from its cached
   * rollup at once and recounts in the background; `refresh` waits for a new count.
   */
  storageTree: (
    opts: { depth?: number; limit?: number; repo?: string; path?: string; offset?: number; refresh?: boolean } = {},
    signal?: AbortSignal,
  ) =>
    request<StorageTree>(`${AF}/v1/storage/tree`, { query: { ...opts, refresh: opts.refresh || undefined }, signal }),
  /** System configuration document (XML; admins). Read for its `<urlBase>`. */
  systemConfiguration: (signal?: AbortSignal) => request<string>(`${AF}/system/configuration`, { text: true, signal }),
  /**
   * Change sections of the system configuration (task 3.8). The body is a YAML
   * merge patch: maps merge, a `null` value removes the entry, lists replace.
   * JSON is valid YAML, so callers pass the patch object.
   */
  patchConfiguration: (patch: Record<string, unknown>) =>
    request<string>(`${AF}/system/configuration`, {
      method: "PATCH",
      body: JSON.stringify(patch, null, 2),
      headers: { "Content-Type": "application/yaml" },
      text: true,
    }),
  /** Set the custom base URL (task 9.1); the body is the URL as plain text, empty to clear it. */
  setBaseUrl: (url: string) =>
    request<string>(`${AF}/system/configuration/baseUrl`, { method: "PUT", body: url, headers: { "Content-Type": "text/plain" }, text: true }),
  /** Run the Maven indexer now over `repos` (all included repositories when empty). */
  runMavenIndexer: (repos: string[], force = false) =>
    request<string>(`${AF}/maven`, { method: "POST", query: { repos: repos.join(","), force: force ? 1 : undefined }, text: true }),
  /** Put back the snapshot taken before a repository's layout was migrated (Hugging Face repositories). */
  restoreLayout: (repoKey: string, packageType = "HuggingFaceML") =>
    request<string>(`${AF}/artifactactions/restore_layout`, { method: "POST", query: { repoKey, packageType }, text: true }),
  /** Export a repository to a folder on the server (task 3.9); answers the server's log as text. */
  exportRepository: (r: RepositoryExportRequest) =>
    request<string>(`${AF}/artifactexport/repository`, { method: "POST", body: r, text: true }),
  /** Import a server folder into one repository, or into every repository when `repo` is empty (task 3.9). */
  importRepositories: (r: RepositoryImportRequest) =>
    request<string>(`${AF}/import/repositories`, {
      method: "POST",
      query: { path: r.path, repo: r.repo || undefined, metadata: r.metadata ? 1 : 0, verbose: r.verbose ? 1 : 0 },
      text: true,
    }),
  /** Background tasks of the server, such as running imports and exports. */
  tasks: (signal?: AbortSignal) =>
    request<{ tasks?: SystemTask[] } | null>(`${AF}/tasks`, { signal }).then((r) => r?.tasks ?? []),
  /** Legacy `.npmrc` fragment (`_auth = …`) for the calling user (REQ-NPM-032). */
  npmAuth: (signal?: AbortSignal) => request<string>(`${AF}/npm/auth`, { text: true, signal }),

  /** REQ-REPOS-019..021: filters + `X-Total-Count` pagination headers. */
  async listRepositories(filter: RepositoryListFilter = {}, signal?: AbortSignal): Promise<Page<RepositorySummary>> {
    const { data, headers } = await requestRaw<RepositorySummary[]>(`${AF}/repositories`, {
      query: filter,
      signal,
    });
    return {
      items: data ?? [],
      total: intHeader(headers, "X-Total-Count"),
      offset: intHeader(headers, "X-Result-Offset"),
      limit: intHeader(headers, "X-Result-Limit"),
    };
  },
  /** REQ-REPOS-022 (admins): full configs of every repository, keyed by class. */
  repositoryConfigurations: (signal?: AbortSignal) =>
    request<RepositoryConfigurations>(`${AF}/repositories/configurations`, { signal }),
  /** Every repository with its last activity, read page by page (`limit`/`offset`, `X-Total-Count`). */
  async listRepositoriesV3(signal?: AbortSignal): Promise<RepositoryV3[]> {
    const limit = 500;
    const all: RepositoryV3[] = [];
    for (let offset = 0; ; offset += limit) {
      const { data, headers } = await requestRaw<RepositoryV3[]>(`${AF}/v3/repositories`, { query: { limit, offset }, signal });
      const page = data ?? [];
      all.push(...page);
      const total = intHeader(headers, "X-Total-Count");
      if (page.length < limit || (total !== undefined && all.length >= total)) return all;
    }
  },
  /** REQ-REPOS-043: delete several repositories; `207` on mixed results, each with its own report. */
  deleteRepositories: (keys: string[]) =>
    request<{ reports?: RepoDeleteReport[] }>(`${AF}/v2/repositories/batch`, { method: "DELETE", body: keys }).then(
      (r) => r?.reports ?? [],
    ),
  getRepository: (key: string, signal?: AbortSignal) =>
    request<RepositoryConfig>(`${AF}/repositories/${encodeURIComponent(key)}`, { signal }),
  createRepository: (config: RepositoryConfig) =>
    request<unknown>(`${AF}/repositories/${encodeURIComponent(config.key)}`, { method: "PUT", body: config }),
  updateRepository: (key: string, patch: Partial<RepositoryConfig>) =>
    request<unknown>(`${AF}/repositories/${encodeURIComponent(key)}`, { method: "POST", body: patch }),
  deleteRepository: (key: string) =>
    request<unknown>(`${AF}/repositories/${encodeURIComponent(key)}`, { method: "DELETE", text: true }),
  /** REQ-REPOS-046: whether a key is taken (in any class). */
  repositoryExists: (repoKey: string, signal?: AbortSignal) =>
    request<RepositoryExistence>(`${AF}/repositories/existence`, { query: { repoKey }, signal }),
  /** Test a remote URL with the given credentials before saving. */
  verifyConnection: (body: { endpoint: string; username?: string; password?: string }) =>
    request<unknown>(`${AF}/system/verifyconnection`, { method: "POST", body, text: true }),
  /** Federated: push this site's configuration of `key` to its members. */
  federationConfigSync: (key: string) =>
    request<unknown>(`${AF}/federation/configSync/${encodeURIComponent(key)}`, { method: "POST", text: true }),
  /** Federated: send the members every artifact they are missing (`force`: resend everything). */
  federationFullSync: (key: string, force = false) =>
    request<unknown>(`${AF}/federation/${force ? "forceFullSync" : "fullSync"}/${encodeURIComponent(key)}`, { method: "POST", text: true }),
  /** Convert a local repository to a federated one (with this site as its only member). */
  federationMigrate: (key: string) =>
    request<unknown>(`${AF}/federation/migrate/${encodeURIComponent(key)}`, { method: "POST", text: true }),
  /** Convert a federated repository back to a local one; the other members keep their copies. */
  federationConvertToLocal: (key: string) =>
    request<unknown>(`${AF}/federation/convertToLocal`, { method: "POST", body: { repoKey: key }, text: true }),
  /** Remove a member from a federated repository and tell the other members. */
  federationRemoveMember: (key: string, memberUrl: string) =>
    request<unknown>(`${AF}/federation/removeMember`, { method: "POST", body: { repoKey: key, memberUrl }, text: true }),
  /** Federation status of one repository: replicated counts, binary tasks and one row per mirror. */
  federationStatus: (key: string, signal?: AbortSignal) =>
    request<FederationRepoStatus>(`${AF}/v2/federation/status/repo/${encodeURIComponent(key)}`, { signal }),
  /** Federation monitoring (task 3.6): federated repositories per state, optionally of one project. */
  federationStateSummary: (project?: string, signal?: AbortSignal) =>
    request<unknown>(`${AF}/federation/status/stateSummary`, { query: { project }, signal }).then(toStateSummary),
  federationStateList: (project?: string, signal?: AbortSignal) =>
    request<unknown>(`${AF}/federation/status/stateList`, { query: { project }, signal }).then(toStateList),
  federationMirrorsLag: (signal?: AbortSignal) => request<FederationMirrorLag[]>(`${AF}/federation/status/mirrorsLag`, { signal }),
  federationUnavailableMirrors: (signal?: AbortSignal) =>
    request<FederationUnavailableMirror[]>(`${AF}/federation/status/unavailableMirrors`, { signal }),
  federationDeployments: (signal?: AbortSignal) => request<FederationDeploymentState[]>(`${AF}/federation/state`, { signal }),
  federationConnectionStates: (key: string, signal?: AbortSignal) =>
    request<FederationConnectionStates>(`${AF}/federation/status/connectionStates/${encodeURIComponent(key)}`, { signal }),
  federationRepoMonitor: (key: string, signal?: AbortSignal) =>
    request<FederationRepoMonitor>(`${AF}/federation/status/repo/${encodeURIComponent(key)}`, { signal }),
  federationSetPriority: (key: string, priority: FederationPriority) =>
    request<unknown>(`${AF}/federation/prioritization/${encodeURIComponent(key)}`, { method: "PUT", body: { priority }, text: true }),
  federationFailures: (key: string, signal?: AbortSignal) =>
    request<FederationBinaryFailure[]>(`${AF}/federation/binaries/failures/list`, { query: { repoKey: key }, signal }),
  /** Replay (retry) failed binary tasks: the given ids, or every failure of the repository. */
  federationReplayFailures: (key: string, ids?: string[]) =>
    request<unknown>(`${AF}/federation/binaries/failures/replay`, { method: "PUT", body: { repoKey: key, ids }, text: true }),
  federationDeleteFailures: (key: string, ids?: string[]) =>
    request<unknown>(`${AF}/federation/binaries/failures/delete`, { method: "DELETE", body: { repoKey: key, ids }, text: true }),
  /** Reconnect the repository's metadata event connections: to one member, or to all of them. */
  federationReconnect: (key: string, memberUrl?: string) =>
    request<unknown>(`${AF}/federation/reconnect`, { method: "POST", body: { repoKey: key, memberUrl }, text: true }),
  /**
   * Replications of a repository (task 3.7): every push target of a local
   * repository, or the pull replication of a remote one. A server that answers
   * one object or "not found" (none set up) gives a list too.
   */
  replications: (key: string, signal?: AbortSignal): Promise<ReplicationConfig[]> =>
    request<ReplicationConfig | ReplicationConfig[]>(`${AF}/replications/${encodeURIComponent(key)}`, { signal }).then(
      (r) => (Array.isArray(r) ? r : r ? [r] : []),
      (e: unknown) => {
        if (e instanceof ApiError && e.status === 404) return [];
        throw e;
      },
    ),
  /** Every replication of the instance, one row per repository and target. */
  allReplications: (signal?: AbortSignal) => request<{ repoKey: string }[]>(`${AF}/replications`, { signal }),
  /** Add a push target (local) or set up the pull replication (remote). */
  createReplication: (key: string, config: ReplicationConfig) =>
    request<unknown>(`${AF}/replications/${encodeURIComponent(key)}`, { method: "PUT", body: config, text: true }),
  /** Change one replication; a push target is found by its `url`. */
  updateReplication: (key: string, config: ReplicationConfig) =>
    request<unknown>(`${AF}/replications/${encodeURIComponent(key)}`, { method: "POST", body: config, text: true }),
  /** Remove one push target (`url`), or the replication of the repository. */
  deleteReplication: (key: string, url?: string) =>
    request<unknown>(`${AF}/replications/${encodeURIComponent(key)}`, { method: "DELETE", query: { url }, text: true }),
  /** Local: the shared schedule and every push target in one call. */
  updateReplications: (key: string, body: MultiPushReplication) =>
    request<unknown>(`${AF}/replications/multiple/${encodeURIComponent(key)}`, { method: "POST", body, text: true }),
  /** Run the replications of a repository now instead of at the next scheduled time. */
  runReplication: (key: string) =>
    request<unknown>(`${AF}/replication/execute/${encodeURIComponent(key)}`, { method: "POST", text: true }),
  replicationStatus: (key: string, signal?: AbortSignal) =>
    request<ReplicationStatus>(`${AF}/replication/${encodeURIComponent(key)}`, { signal }),
  replicationBlockState: (signal?: AbortSignal) => request<ReplicationBlockState>(`${AF}/system/replications`, { signal }),
  /** Block (`block: true`) or unblock push and/or pull replications on this site. */
  setReplicationsBlocked: (block: boolean, which: { push: boolean; pull: boolean }) =>
    request<unknown>(`${AF}/system/replications/${block ? "block" : "unblock"}`, {
      method: "POST",
      query: { push: String(which.push), pull: String(which.pull) },
      text: true,
    }),
  /** Rebuild the package index of a repository; `path` from `reindexPath` (relative to the API root). */
  reindex: (path: string) => request<unknown>(`${AF}/${path}`, { method: "POST", text: true }),

  /** REQ-REPOS-028: file info or folder listing. */
  storage: (repo: string, path = "", signal?: AbortSignal) => request<StorageItem>(storageUrl(repo, path), { signal }),
  /** Download statistics of a file (`?stats`). */
  stats: (repo: string, path: string, signal?: AbortSignal) =>
    request<StorageStats>(`${storageUrl(repo, path)}?stats`, { signal }),
  /** Properties of an item (`?properties`); an item without properties answers 404, which is `{}` here. */
  properties: (repo: string, path: string, signal?: AbortSignal) =>
    request<{ properties?: ItemProperties }>(`${storageUrl(repo, path)}?properties`, { signal })
      .then((r) => r?.properties ?? {})
      .catch((e: unknown) => {
        if (e instanceof ApiError && e.status === 404) return {};
        throw e;
      }),
  /** Add properties (existing keys get the new values), optionally on everything under a folder. */
  setProperties: (repo: string, path: string, props: ItemProperties, recursive = false) =>
    request<unknown>(
      `${storageUrl(repo, path)}?properties=${encodeURIComponent(propertiesParam(props))}&recursive=${recursive ? 1 : 0}`,
      { method: "PUT", text: true },
    ),
  /** Remove properties by key, optionally on everything under a folder. */
  deleteProperties: (repo: string, path: string, keys: string[], recursive = false) =>
    request<unknown>(
      `${storageUrl(repo, path)}?properties=${encodeURIComponent(keys.map(escapeProp).join(","))}&recursive=${recursive ? 1 : 0}`,
      { method: "DELETE", text: true },
    ),
  /** Replace property values in one call (`null` removes a key); comma-separated string = several values. */
  patchProperties: (repo: string, path: string, props: Record<string, string | null>, recursive = false) =>
    request<unknown>(`${itemUrl("metadata", repo, path)}?recursiveProperties=${recursive ? 1 : 0}`, {
      method: "PATCH",
      body: { props },
      text: true,
    }),

  /** Compute and store the SHA-256 of a file (or of every file under a folder). */
  calculateSha256: (repoKey: string, path: string) =>
    request<unknown>(`${AF}/checksum/sha256`, { method: "POST", body: { repoKey, path: `/${path.replace(/^\/+/, "")}` } }),

  /**
   * File list of a folder (`?list&deep=0`). On a remote repository this lists
   * the upstream, including items that are not cached yet.
   */
  fileList: (repo: string, path = "", signal?: AbortSignal) => {
    const url = `${storageUrl(repo, path)}?list&deep=0&listFolders=1`;
    return request<FileList>(url, { signal }).then((r) => ({ ...r, files: r?.files ?? [] }));
  },

  /** Permission targets granting a user (directly or via its groups) something (REQ-SECURITY-025). */
  userPermissions: (user: string, signal?: AbortSignal) =>
    request<PrincipalPermission[]>(`${AF}/v2/security/permissions/users/${encodeURIComponent(user)}`, { signal }).then((r) => r ?? []),
  /** Permission targets granting a group something. */
  groupPermissions: (group: string, signal?: AbortSignal) =>
    request<PrincipalPermission[]>(`${AF}/v2/security/permissions/groups/${encodeURIComponent(group)}`, { signal }).then((r) => r ?? []),

  listUsers: (signal?: AbortSignal) => request<UserSummary[]>(`${AF}/security/users`, { signal }),

  /** Quick search by file name (`*` and `?` wildcards); `repos` is a comma-separated list. */
  searchArtifact: (name: string, repos?: string, signal?: AbortSignal) =>
    request<ArtifactSearchResult>(`${AF}/search/artifact`, { query: { name, repos }, signal }).then((r) => r?.results ?? []),
  /** Name search with every hit's size and dates (`X-Result-Detail: info`). */
  searchArtifactInfo: (name: string, repos?: string, signal?: AbortSignal) =>
    request<{ results?: ArtifactSearchInfo[] }>(`${AF}/search/artifact`, {
      query: { name, repos },
      headers: { "X-Result-Detail": "info" },
      signal,
    }).then((r) => r?.results ?? []),
  /**
   * Advanced artifact searches (task 4.2). Each answers `{results: [...]}`; a
   * 404 ("No results found") is an empty list. `repos` is comma-separated.
   */
  searchAdvanced: (
    kind: "prop" | "checksum" | "badChecksum" | "gavc" | "dates" | "creation" | "usage",
    query: Query,
    signal?: AbortSignal,
  ) =>
    request<{ results?: ArtifactSearchInfo[] }>(`${AF}/search/${kind}`, { query, headers: { "X-Result-Detail": "info" }, signal })
      .then((r) => r?.results ?? [])
      .catch(emptyOn404<ArtifactSearchInfo>),
  /** Archives holding an entry (class or file name, `*`/`?` wildcards). */
  searchArchive: (name: string, repos?: string, signal?: AbortSignal) =>
    request<{ results?: ArchiveEntryResult[] }>(`${AF}/search/archive`, { query: { name, repos }, signal })
      .then((r) => r?.results ?? [])
      .catch(emptyOn404<ArchiveEntryResult>),
  /** Builds that used the file with this SHA-1. */
  searchDependency: (sha1: string, signal?: AbortSignal) =>
    request<{ results?: DependencyResult[] }>(`${AF}/search/dependency`, { query: { sha1 }, signal })
      .then((r) => r?.results ?? [])
      .catch(emptyOn404<DependencyResult>),
  /** Pattern search, `pattern=<repo>:<path pattern>`. */
  searchPattern: (pattern: string, signal?: AbortSignal) =>
    request<PatternSearchResult>(`${AF}/search/pattern`, { query: { pattern }, signal }).then((r) => ({
      ...r,
      files: r?.files ?? [],
    })),
  /** AQL query (plain-text body, REQ-CLI-014); answers the matched items and their range. */
  aql: <T = AqlItem>(query: string, signal?: AbortSignal) =>
    request<AqlResult<T>>(`${AF}/search/aql`, { method: "POST", body: query, headers: { "Content-Type": "text/plain" }, signal }).then(
      (r) => ({ ...r, results: r?.results ?? [] }),
    ),
  /** Arsenal's package index: one page of the packages the caller reads, filtered and paged on the server. */
  packageIndex: ({ repos, ...q }: PackageIndexQuery, signal?: AbortSignal) =>
    request<PackageIndexPage>(`${AF}/v1/packages/index`, { query: { ...q, repos: repos?.join(",") }, signal }),
  recentReleases: ({ repos, limit }: { repos?: string[]; limit: number }, signal?: AbortSignal) =>
    request<RecentReleases>(`${AF}/v1/packages/index/recent`, { query: { repos: repos?.join(","), limit }, signal }),
  /** One package of the index with its versions and files; an unknown or unreadable package answers 404. */
  packageDetail: ({ repos, ...q }: { type: string; name: string; repos?: string[] }, signal?: AbortSignal) =>
    request<PackageIndexStamp & { package: PackageIndexPackage }>(`${AF}/v1/packages/index/package`, {
      query: { ...q, repos: repos?.join(",") },
      signal,
    }),
  /** Versions of a GAVC coordinate (`g`, `a`, optionally `repos`); no match answers 404, which is `[]` here. */
  searchVersions: (q: VersionQuery, signal?: AbortSignal) =>
    request<VersionsResult>(`${AF}/search/versions`, { query: q, signal })
      .then((r) => r?.results ?? [])
      .catch((e: unknown) => {
        if (e instanceof ApiError && e.status === 404) return [];
        throw e;
      }),
  /** Latest version of a GAVC coordinate (plain text); no match answers 404, which is `undefined` here. */
  latestVersion: (q: VersionQuery, signal?: AbortSignal) =>
    request<string>(`${AF}/search/latestVersion`, { query: q, text: true, signal })
      .then((v) => v.trim() || undefined)
      .catch((e: unknown) => {
        if (e instanceof ApiError && e.status === 404) return undefined;
        throw e;
      }),
  /** A stored text file (readme, SKILL.md) read through the repository. */
  fileText: (repo: string, path: string, signal?: AbortSignal) => request<string>(artifactoryPaths.file(repo, path), { text: true, signal }),
  /** Build names, optionally of one project. */
  listBuilds: (project?: string, signal?: AbortSignal) =>
    request<BuildList>(`${AF}/build`, { query: { project }, signal }).then((r) => r?.builds ?? []),
  /**
   * Artifacts a build run deployed (`buildNumber` may be `LATEST`). A build
   * without matching artifacts answers 404; that is an empty result here.
   */
  searchBuildArtifacts: (query: BuildArtifactsQuery, signal?: AbortSignal) =>
    request<BuildArtifactsResult>(`${AF}/search/buildArtifacts`, { method: "POST", body: query, signal })
      .then((r) => r?.results ?? [])
      .catch((e: unknown) => {
        if (e instanceof ApiError && e.status === 404) return [];
        throw e;
      }),

  /** Copy a file or folder (folders recursively, properties included); `dry` changes nothing. */
  copy: (repo: string, path: string, toRepo: string, toPath: string, opts: TransferOptions = {}) =>
    transfer("copy", repo, path, toRepo, toPath, opts),
  /** Move a file or folder: a copy that then removes the source. */
  move: (repo: string, path: string, toRepo: string, toPath: string, opts: TransferOptions = {}) =>
    transfer("move", repo, path, toRepo, toPath, opts),
  /** Delete a file, or a folder and everything under it (`DELETE /artifactory/{repo}/{path}`). */
  deleteItem: (repo: string, path: string, folder = false) =>
    request<unknown>(`${artifactoryPaths.file(repo, path)}${folder ? "/" : ""}`, { method: "DELETE", text: true }),
  /** Delete a container tag with everything it holds, all architectures of a multi-arch tag (REQ-OCI-032, admins). */
  deleteDockerTag: (repo: string, image: string, tag: string) =>
    request<unknown>(`${AF}/docker/${encodeURIComponent(repo)}/v2/delete`, {
      method: "DELETE",
      body: { dockerRepository: image, tag },
      text: true,
    }),

  /** Put an item of the trash can back, at its original place or at `to` (`<repo>/<path>`). */
  trashRestore: (trashPath: string, to?: string) =>
    request<unknown>(`${AF}/trash/restore/${encodePath(trashPath)}`, { method: "POST", query: { to }, text: true }),
  /** Remove an item (or folder) of the trash can for good. */
  trashClean: (trashPath: string) =>
    request<unknown>(`${AF}/trash/clean/${encodePath(trashPath)}`, { method: "DELETE", text: true }),
  /** Remove everything in the trash can for good (admins). */
  trashEmpty: () => request<unknown>(`${AF}/trash/empty`, { method: "POST", text: true }),

  /** Upload a file (REQ-CLI-009..010, REQ-MAVEN-004), with progress; properties ride along as matrix parameters. */
  deploy: (repo: string, path: string, file: Blob, opts: DeployOptions = {}) =>
    upload<DeployResult>(deployUrl(repo, path, opts.properties), file, {
      headers: {
        "Content-Type": "application/octet-stream",
        ...checksumHeaders(opts.checksums),
        ...(opts.explode ? { "X-Explode-Archive": "true" } : {}),
      },
      onProgress: opts.onProgress,
      signal: opts.signal,
    }).then((r) => r.data),
  /**
   * Deploy by checksum (REQ-CLI-011..012): create the item from content the
   * server already holds, without sending the body. Resolves `undefined` when
   * the server does not hold it (404), so the caller uploads the file.
   */
  deployByChecksum: (repo: string, path: string, checksums: { sha1: string; sha256?: string }, opts: Pick<DeployOptions, "properties" | "signal"> = {}) =>
    upload<DeployResult>(deployUrl(repo, path, opts.properties), null, {
      headers: { "X-Checksum-Deploy": "true", ...checksumHeaders(checksums) },
      signal: opts.signal,
    })
      .then((r) => r.data ?? {})
      .catch((e: unknown) => {
        if (e instanceof ApiError && e.status === 404) return undefined;
        throw e;
      }),
  /** Generate and deploy a POM next to a deployed jar that has none. */
  generatePom: (repo: string, jarPath: string) =>
    request<unknown>(`${AF}/maven/generatePom/${encodeURIComponent(repo)}/${encodePath(jarPath)}`, { method: "POST", text: true }),

  /** PyPI JSON API for one version of a project (REQ-PYPI-026). */
  pypiVersion: (repo: string, pkg: string, version: string, signal?: AbortSignal) =>
    request<PypiVersionInfo>(
      `${AF}/pypi/${encodeURIComponent(repo)}/pypi/${encodeURIComponent(pkg)}/${encodeURIComponent(version)}/json`,
      { signal },
    ),
  /** Tags of a container image (REQ-OCI-028); an unknown image answers 404. */
  dockerTags: (repo: string, image: string, signal?: AbortSignal) =>
    request<DockerTagList>(`${AF}/docker/${encodeURIComponent(repo)}/v2/${encodePath(image)}/tags/list`, { signal }).then((r): { name: string; tags: string[] } => ({
      name: r?.name ?? image,
      tags: r?.tags ?? [],
    })),
  /** A stored JSON file (manifest, manifest list, image config blob) read through the repository. */
  fileJson: <T>(repo: string, path: string, signal?: AbortSignal) => request<T>(artifactoryPaths.file(repo, path), { signal }),
};
