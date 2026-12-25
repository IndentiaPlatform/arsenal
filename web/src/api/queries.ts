/** react-query keys and option factories, one place for cache identities. */
import { queryOptions } from "@tanstack/react-query";
import { access } from "./access";
import { artifactory } from "./artifactory";
import { served } from "./served";
import { auth } from "./auth";
import { users } from "./users";
import { profile } from "./profile";
import { groups } from "./groups";
import { roles } from "./roles";
import { projects as projectApi } from "./projects";
import { environments as environmentApi } from "./environments";
import { securitySettings } from "./security";
import { permissions as accessPermissions } from "./permissions";
import { ApiError } from "./http";
import type { ImageConfig, ImageManifest, ManifestList, RepositoryListFilter } from "./types";
import { runSearch, type SearchType } from "../search/model";
import { runArtifactSearch } from "../search/artifactSearch";
import { runAdvancedSearch, type AdvancedQuery } from "../search/advancedSearch";
import { sameArtifact } from "../artifacts/details/model";
import { lockPolicyFromAccess, lockPolicyFromClassic } from "../security/model";
import { repositoryUsages, type ProjectRepositories } from "../projects/model";
import { consumersOf, sharedReposOf } from "../projects/sharing";
import { environmentNames } from "../environments/model";

export const keys = {
  me: ["auth", "me"] as const,
  /** Everything of user administration (task 5.1); invalidate this after a change. */
  users: ["users"] as const,
  userList: ["users", "list"] as const,
  lockedUsers: ["users", "locked"] as const,
  user: (name: string) => ["users", "detail", name] as const,
  /** Everything of group administration (task 5.2); invalidate this after a change. */
  groups: ["groups"] as const,
  groupList: ["groups", "list"] as const,
  group: (name: string) => ["groups", "detail", name] as const,
  /** Global roles (task 5.6); invalidate this after a change. */
  roles: ["roles"] as const,
  roleList: ["roles", "list"] as const,
  role: (name: string) => ["roles", "detail", name] as const,
  /** Permission administration (task 5.3); invalidate this after a change. */
  permissionAdmin: ["permission-admin"] as const,
  permissionList: ["permission-admin", "list"] as const,
  permission: (name: string) => ["permission-admin", "detail", name] as const,
  version: ["system", "version"] as const,
  repositories: (f: RepositoryListFilter) => ["repositories", f] as const,
  repository: (key: string) => ["repositories", "detail", key] as const,
  federationStatus: (key: string) => ["repositories", "federation-status", key] as const,
  /** Everything of the federation monitoring pages (task 3.6); invalidate this to refresh them. */
  federationMonitor: ["federation-monitor"] as const,
  federationSummary: (project?: string) => ["federation-monitor", "summary", project ?? null] as const,
  federationStates: (project?: string) => ["federation-monitor", "states", project ?? null] as const,
  federationMirrorsLag: ["federation-monitor", "mirrors-lag"] as const,
  federationUnavailable: ["federation-monitor", "unavailable"] as const,
  federationDeployments: ["federation-monitor", "deployments"] as const,
  federationConnections: (key: string) => ["federation-monitor", "connections", key] as const,
  federationRepoMonitor: (key: string) => ["federation-monitor", "repo", key] as const,
  federationFailures: (key: string) => ["federation-monitor", "failures", key] as const,
  /** Everything of replication (task 3.7); invalidate this after a change. */
  replication: ["replication"] as const,
  replications: (key: string) => ["replication", "configs", key] as const,
  allReplications: ["replication", "all"] as const,
  replicationStatus: (key: string) => ["replication", "status", key] as const,
  replicationBlock: ["replication", "block"] as const,
  tasks: ["system", "tasks"] as const,
  storage: (repo: string, path: string) => ["storage", repo, path] as const,
  stats: (repo: string, path: string) => ["storage", repo, path, "stats"] as const,
  properties: (repo: string, path: string) => ["storage", repo, path, "properties"] as const,
  virtualConfigs: ["repositories", "virtual-configs"] as const,
  repositoryConfigurations: ["repositories", "configurations"] as const,
  repositoryActivity: ["repositories", "v3"] as const,
  permissions: (kind: "user" | "group", name: string) => ["permissions", kind, name] as const,
  itemBuilds: (project: string | undefined, repo: string, path: string) =>
    ["builds", "producing", project ?? null, repo, path] as const,
  pypiVersion: (repo: string, name: string, version: string) => ["pypi", repo, name, version] as const,
  dockerTags: (repo: string, image: string) => ["docker", repo, image, "tags"] as const,
  dockerManifest: (repo: string, folder: string, file?: string) => ["docker", repo, folder, "manifest", file ?? null] as const,
  dockerConfig: (repo: string, path: string) => ["docker", repo, path, "config"] as const,
  tokens: ["access", "tokens"] as const,
  ownTokens: ["access", "tokens", "own"] as const,
  passwordExpirationPolicy: ["security", "password-expiration-policy"] as const,
  /** Security settings (task 5.7). */
  systemSecurity: ["security", "system"] as const,
  passwordPolicy: ["security", "password-policy"] as const,
  userLockPolicy: ["security", "user-lock-policy"] as const,
  basicAuthentication: ["security", "basic-authentication"] as const,
  tokenDefaultExpiry: ["access", "config", "token", "default_expiry"] as const,
  /** Prefix of every project query: invalidating it refreshes the list, details and repository usage. */
  projects: ["access", "projects"] as const,
  project: (key: string) => ["access", "projects", "detail", key] as const,
  projectRepositories: ["access", "projects", "repositories"] as const,
  /** Members of a project (task 6.2); invalidate `projectMembers(key)` after a change. */
  projectMembers: (key: string) => ["access", "projects", "members", key] as const,
  projectMemberList: (key: string, kind: "users" | "groups") => ["access", "projects", "members", key, kind] as const,
  /** Roles of a project (task 6.2); invalidate `projectRoles(key)` after a change. */
  projectRoles: (key: string) => ["access", "projects", "roles", key] as const,
  projectRoleList: (key: string) => ["access", "projects", "roles", key, "list"] as const,
  projectRole: (key: string, name: string) => ["access", "projects", "roles", key, "detail", name] as const,
  /** Repository sharing (task 6.3): invalidate `projectSharing` after a share or unshare. */
  projectSharing: ["access", "projects", "sharing"] as const,
  projectShared: (key: string) => ["access", "projects", "sharing", "into", key] as const,
  repositoryConsumers: (repo: string) => ["access", "projects", "sharing", "consumers", repo] as const,
  /** Environments (task 6.4): invalidate `environments` after a change. `environmentList()` is the global list. */
  environments: ["access", "environments"] as const,
  environmentList: (project?: string) => ["access", "environments", project ?? null] as const,
  storageInfo: ["storage", "info"] as const,
  storageTree: ["storage", "tree"] as const,
  systemConfiguration: ["system", "configuration"] as const,
  npmAuth: ["npm", "auth"] as const,
  search: (type: SearchType, q: string, project?: string) => ["search", type, q, project ?? null] as const,
  artifactSearch: (q: string, scope: string[] | undefined) => ["search", "artifact-results", q, scope ?? null] as const,
  advancedSearch: (query: AdvancedQuery, scope: string[] | undefined) => ["search", "advanced", query, scope ?? null] as const,
};

export const me = () =>
  queryOptions({ queryKey: keys.me, queryFn: ({ signal }) => auth.me(signal), retry: false, staleTime: 60_000 });
export const version = () => queryOptions({ queryKey: keys.version, queryFn: () => artifactory.version() });
export const repositories = (f: RepositoryListFilter = {}) =>
  queryOptions({ queryKey: keys.repositories(f), queryFn: ({ signal }) => artifactory.listRepositories(f, signal) });
export const repository = (key: string) =>
  queryOptions({ queryKey: keys.repository(key), queryFn: ({ signal }) => artifactory.getRepository(key, signal) });
export const federationStatus = (key: string) =>
  queryOptions({ queryKey: keys.federationStatus(key), queryFn: ({ signal }) => artifactory.federationStatus(key, signal) });
export const federationSummary = (project?: string) =>
  queryOptions({ queryKey: keys.federationSummary(project), queryFn: ({ signal }) => artifactory.federationStateSummary(project, signal) });
export const federationStates = (project?: string) =>
  queryOptions({ queryKey: keys.federationStates(project), queryFn: ({ signal }) => artifactory.federationStateList(project, signal) });
export const federationMirrorsLag = () =>
  queryOptions({ queryKey: keys.federationMirrorsLag, queryFn: ({ signal }) => artifactory.federationMirrorsLag(signal) });
export const federationUnavailable = () =>
  queryOptions({ queryKey: keys.federationUnavailable, queryFn: ({ signal }) => artifactory.federationUnavailableMirrors(signal) });
export const federationDeployments = () =>
  queryOptions({ queryKey: keys.federationDeployments, queryFn: ({ signal }) => artifactory.federationDeployments(signal) });
export const federationConnections = (key: string) =>
  queryOptions({ queryKey: keys.federationConnections(key), queryFn: ({ signal }) => artifactory.federationConnectionStates(key, signal) });
export const federationRepoMonitor = (key: string) =>
  queryOptions({ queryKey: keys.federationRepoMonitor(key), queryFn: ({ signal }) => artifactory.federationRepoMonitor(key, signal) });
export const federationFailures = (key: string) =>
  queryOptions({ queryKey: keys.federationFailures(key), queryFn: ({ signal }) => artifactory.federationFailures(key, signal) });
export const allReplications = () =>
  queryOptions({ queryKey: keys.allReplications, queryFn: ({ signal }) => artifactory.allReplications(signal) });
export const replications = (key: string) =>
  queryOptions({ queryKey: keys.replications(key), queryFn: ({ signal }) => artifactory.replications(key, signal) });
export const replicationStatus = (key: string) =>
  queryOptions({ queryKey: keys.replicationStatus(key), queryFn: ({ signal }) => artifactory.replicationStatus(key, signal) });
export const replicationBlock = () =>
  queryOptions({ queryKey: keys.replicationBlock, queryFn: ({ signal }) => artifactory.replicationBlockState(signal) });
export const tasks = () => queryOptions({ queryKey: keys.tasks, queryFn: ({ signal }) => artifactory.tasks(signal) });
export const repositoryConfigurations = () =>
  queryOptions({
    queryKey: keys.repositoryConfigurations,
    queryFn: ({ signal }) => artifactory.repositoryConfigurations(signal),
  });
export const repositoryActivity = () =>
  queryOptions({ queryKey: keys.repositoryActivity, queryFn: ({ signal }) => artifactory.listRepositoriesV3(signal) });
export const storage = (repo: string, path: string) =>
  queryOptions({ queryKey: keys.storage(repo, path), queryFn: ({ signal }) => artifactory.storage(repo, path, signal) });
export const tokens = () => queryOptions({ queryKey: keys.tokens, queryFn: ({ signal }) => access.listTokens(signal) });
export const ownTokens = () => queryOptions({ queryKey: keys.ownTokens, queryFn: ({ signal }) => access.listOwnTokens(signal) });
export const passwordExpirationPolicy = () =>
  queryOptions({
    queryKey: keys.passwordExpirationPolicy,
    queryFn: ({ signal }) => profile.passwordExpirationPolicy(signal),
    staleTime: 60_000,
  });
/** Security settings (task 5.7): always read afresh when the page opens. */
export const systemSecurity = () =>
  queryOptions({ queryKey: keys.systemSecurity, queryFn: ({ signal }) => securitySettings.system(signal), staleTime: 0 });
export const passwordPolicy = () =>
  queryOptions({ queryKey: keys.passwordPolicy, queryFn: ({ signal }) => securitySettings.passwordPolicy(signal), staleTime: 0 });
export const basicAuthentication = () =>
  queryOptions({ queryKey: keys.basicAuthentication, queryFn: ({ signal }) => securitySettings.basicAuthentication(signal), staleTime: 0 });
/** The Access lock policy, or the classic one when Access does not answer. */
export const userLockPolicy = () =>
  queryOptions({
    queryKey: keys.userLockPolicy,
    staleTime: 0,
    queryFn: async ({ signal }) => {
      try {
        return lockPolicyFromAccess(await securitySettings.userLockPolicy(signal));
      } catch (e) {
        if (signal.aborted) throw e;
        return lockPolicyFromClassic(await securitySettings.classicUserLockPolicy(signal));
      }
    },
  });
export const tokenDefaultExpiry = () =>
  queryOptions({ queryKey: keys.tokenDefaultExpiry, queryFn: ({ signal }) => access.tokenDefaultExpiry(signal), staleTime: 60_000 });
export const projects = () =>
  queryOptions({ queryKey: keys.projects, queryFn: ({ signal }) => access.listProjects(signal), staleTime: 60_000 });
export const project = (key: string) =>
  queryOptions({ queryKey: keys.project(key), queryFn: ({ signal }) => projectApi.get(key, signal) });
export const projectMembers = (key: string, kind: "users" | "groups") =>
  queryOptions({ queryKey: keys.projectMemberList(key, kind), queryFn: ({ signal }) => projectApi.members(key, kind, signal) });
export const projectRoleList = (key: string) =>
  queryOptions({ queryKey: keys.projectRoleList(key), queryFn: ({ signal }) => projectApi.roles(key, signal) });
export const projectRole = (key: string, name: string) =>
  queryOptions({ queryKey: keys.projectRole(key, name), queryFn: ({ signal }) => projectApi.role(key, name, signal) });
/** Lookups run this many at a time. */
const LOOKUP_BATCH = 8;
/**
 * Every repository of the storage summary with its size and the project it
 * is assigned to (task 6.1). A repository whose lookup fails is listed in
 * `failed` and counted in no project.
 */
/** Global environments (`project` undefined) or a project's own, as names in the server's order (task 6.4). */
export const environments = (project?: string) =>
  queryOptions({
    queryKey: keys.environmentList(project),
    queryFn: async ({ signal }) => environmentNames(await environmentApi.list(project, signal)),
  });
export const projectRepositories = () =>
  queryOptions({
    queryKey: keys.projectRepositories,
    queryFn: async ({ signal }): Promise<ProjectRepositories> => {
      const usages = repositoryUsages(await artifactory.storageInfo(signal));
      const failed: string[] = [];
      for (let i = 0; i < usages.length; i += LOOKUP_BATCH) {
        await Promise.all(
          usages.slice(i, i + LOOKUP_BATCH).map(async (u) => {
            try {
              u.project = await projectApi.repositoryProject(u.key, signal);
            } catch (e) {
              if (signal.aborted) throw e;
              failed.push(u.key);
            }
          }),
        );
      }
      return { repos: usages, failed: failed.sort() };
    },
  });
/** Repositories shared into a project (task 6.3), without the project's own. */
export const projectShared = (key: string) =>
  queryOptions({ queryKey: keys.projectShared(key), queryFn: async ({ signal }) => sharedReposOf(await projectApi.connectableRepos(key, signal), key) });
/** Projects a repository is shared with (task 6.3). */
export const repositoryConsumers = (repo: string) =>
  queryOptions({ queryKey: keys.repositoryConsumers(repo), queryFn: async ({ signal }) => consumersOf(await projectApi.projectScopedConsumers(repo, signal)) });
export const storageInfo = () =>
  queryOptions({ queryKey: keys.storageInfo, queryFn: ({ signal }) => artifactory.storageInfo(signal) });
/** Depth and width of the storage tree the repository overview shows. */
export const STORAGE_TREE = { depth: 3, limit: 25 } as const;
/**
 * The server's cached storage rollup (files and bytes per repository and folder). While the
 * server recounts in the background the answer says so, and it is asked again a little later.
 */
export const storageTree = () =>
  queryOptions({
    queryKey: keys.storageTree,
    queryFn: ({ signal }) => artifactory.storageTree(STORAGE_TREE, signal),
    enabled: served("GET /artifactory/api/v1/storage/tree"),
    staleTime: 60_000,
    refetchInterval: (q) => (q.state.data?.refreshing ? 5_000 : false),
  });
export const systemConfiguration = () =>
  queryOptions({
    queryKey: keys.systemConfiguration,
    queryFn: ({ signal }) => artifactory.systemConfiguration(signal),
    // Readers that only want `<urlBase>` fall back to the page origin without it.
    enabled: served("GET /artifactory/api/system/configuration"),
    retry: false,
    staleTime: 5 * 60_000,
  });
export const npmAuth = () =>
  queryOptions({ queryKey: keys.npmAuth, queryFn: ({ signal }) => artifactory.npmAuth(signal), staleTime: 60_000 });
export const search = (type: SearchType, q: string, project?: string) =>
  queryOptions({
    queryKey: keys.search(type, q.trim(), project),
    queryFn: ({ signal }) => runSearch(type, q, project, signal),
    enabled: q.trim().length > 0,
    staleTime: 30_000,
  });
/** Advanced artifact search (task 4.2) over the given repositories (`undefined` = all). */
export const advancedSearch = (query: AdvancedQuery, scope: string[] | undefined) =>
  queryOptions({
    queryKey: keys.advancedSearch(query, scope),
    queryFn: ({ signal }) => runAdvancedSearch(query, scope, signal),
    staleTime: 30_000,
  });
/** Artifact result page: name or `repo:path` search over the given repositories (`undefined` = all). */
export const artifactSearch = (q: string, scope: string[] | undefined) =>
  queryOptions({
    queryKey: keys.artifactSearch(q.trim(), scope),
    queryFn: ({ signal }) => runArtifactSearch(q, scope, signal),
    enabled: q.trim().length > 0,
    staleTime: 30_000,
  });
export const stats = (repo: string, path: string) =>
  queryOptions({ queryKey: keys.stats(repo, path), queryFn: ({ signal }) => artifactory.stats(repo, path, signal) });
export const properties = (repo: string, path: string) =>
  queryOptions({ queryKey: keys.properties(repo, path), queryFn: ({ signal }) => artifactory.properties(repo, path, signal) });

/** Config documents of every virtual repository (their member lists and patterns). */
export const virtualConfigs = () =>
  queryOptions({
    queryKey: keys.virtualConfigs,
    queryFn: async ({ signal }) => {
      const { items } = await artifactory.listRepositories({ type: "virtual" }, signal);
      return Promise.all(items.map((r) => artifactory.getRepository(r.key, signal)));
    },
    staleTime: 60_000,
  });

export const permissions = (kind: "user" | "group", name: string) =>
  queryOptions({
    queryKey: keys.permissions(kind, name),
    queryFn: ({ signal }) =>
      kind === "user" ? artifactory.userPermissions(name, signal) : artifactory.groupPermissions(name, signal),
    enabled: name.trim().length > 0,
  });

/** Most builds checked for the artifacts of their latest run. */
export const ITEM_BUILDS_LIMIT = 25;

/**
 * Builds whose latest run deployed `<repo>/<path>`: the build names (of the
 * header project), each checked with a build-artifacts search.
 */
export const itemBuilds = (project: string | undefined, repo: string, path: string) =>
  queryOptions({
    queryKey: keys.itemBuilds(project, repo, path),
    queryFn: async ({ signal }) => {
      const builds = (await artifactory.listBuilds(project, signal)).slice(0, ITEM_BUILDS_LIMIT);
      const hits = await Promise.all(
        builds.map(async (b) => {
          const name = decodeURIComponent(b.uri.replace(/^\//, ""));
          const found = await artifactory.searchBuildArtifacts({ buildName: name, buildNumber: "LATEST", repos: [repo] }, signal);
          return found.some((f) => sameArtifact(f.downloadUri, repo, path)) ? [{ name, lastStarted: b.lastStarted }] : [];
        }),
      );
      return hits.flat();
    },
  });

export const pypiVersion = (repo: string, name: string, version: string) =>
  queryOptions({
    queryKey: keys.pypiVersion(repo, name, version),
    queryFn: ({ signal }) => artifactory.pypiVersion(repo, name, version, signal),
  });

export const dockerTags = (repo: string, image: string) =>
  queryOptions({
    queryKey: keys.dockerTags(repo, image),
    queryFn: ({ signal }) =>
      artifactory.dockerTags(repo, image, signal).catch((e: unknown) => {
        // Not an image: the folder is not a tag.
        if (e instanceof ApiError && e.status === 404) return { name: image, tags: [] as string[] };
        throw e;
      }),
    staleTime: 30_000,
  });

export type TagManifest = { file: string; manifest: ImageManifest | ManifestList };

/**
 * Manifest of the tag stored in `<folder>`: `file` when known, else
 * `manifest.json`, falling back to `list.manifest.json` for a multi-arch tag.
 */
export const dockerManifest = (repo: string, folder: string, file?: string) =>
  queryOptions({
    queryKey: keys.dockerManifest(repo, folder, file),
    queryFn: async ({ signal }): Promise<TagManifest> => {
      const get = (f: string) => artifactory.fileJson<ImageManifest | ManifestList>(repo, `${folder}/${f}`, signal);
      if (file) return { file, manifest: await get(file) };
      try {
        return { file: "manifest.json", manifest: await get("manifest.json") };
      } catch (e) {
        if (!(e instanceof ApiError) || e.status !== 404) throw e;
        return { file: "list.manifest.json", manifest: await get("list.manifest.json") };
      }
    },
  });

/** Image config blob, stored next to the manifest as `sha256__<hex>`. */
export const dockerConfig = (repo: string, path: string) =>
  queryOptions({
    queryKey: keys.dockerConfig(repo, path),
    queryFn: ({ signal }) => artifactory.fileJson<ImageConfig>(repo, path, signal),
    staleTime: Infinity,
  });

/** Every user (task 5.1). */
export const userList = () => queryOptions({ queryKey: keys.userList, queryFn: ({ signal }) => users.list(signal) });
/** Names of the users locked out after failed sign-ins. */
export const lockedUsers = () => queryOptions({ queryKey: keys.lockedUsers, queryFn: ({ signal }) => users.locked(signal) });
export const user = (name: string) => queryOptions({ queryKey: keys.user(name), queryFn: ({ signal }) => users.get(name, signal) });

/** Every global role (task 5.6). */
export const roleList = () => queryOptions({ queryKey: keys.roleList, queryFn: ({ signal }) => roles.list(signal) });
export const role = (name: string) => queryOptions({ queryKey: keys.role(name), queryFn: ({ signal }) => roles.get(name, signal) });

/** Every group name (task 5.2). */
export const groupList = () => queryOptions({ queryKey: keys.groupList, queryFn: ({ signal }) => groups.list(signal) });
export const group = (name: string) => queryOptions({ queryKey: keys.group(name), queryFn: ({ signal }) => groups.get(name, signal) });

/** Statuses that mean the access service does not serve permissions (task 5.3). */
const NOT_SERVED = new Set([404, 405, 501]);

/**
 * Every permission name (task 5.3). When the access service does not serve
 * permissions, the names come from the read-only content-service list and
 * `readOnly` is set.
 */
export const permissionList = () =>
  queryOptions({
    queryKey: keys.permissionList,
    queryFn: async ({ signal }): Promise<{ names: string[]; readOnly: boolean }> => {
      try {
        return { names: await accessPermissions.list(signal), readOnly: false };
      } catch (e) {
        if (!(e instanceof ApiError) || !NOT_SERVED.has(e.status)) throw e;
        return { names: await accessPermissions.legacyList(signal), readOnly: true };
      }
    },
  });
export const permission = (name: string) =>
  queryOptions({ queryKey: keys.permission(name), queryFn: ({ signal }) => accessPermissions.get(name, signal) });
