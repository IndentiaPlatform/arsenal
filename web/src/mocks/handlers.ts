/**
 * msw handlers for the public REST surface + native auth. Used by unit/page
 * tests (node) and by `VITE_MOCK=1` dev mode (browser service worker).
 */
import {operationHandlers,resetOperations} from "./operations";
import { workspaceHandlers,resetWorkspace } from "./workspace";
import { http, HttpResponse } from "msw";
import type { AccessGroup, KeyPair, LifecycleAnswer, PromotionRequest, PromotionStatus, ReleaseBundlePatch, ReleaseBundleRecord, ReleaseBundleCreateRequest, ReleaseBundleExportRequest, ReleaseBundleExportStatus, ReleaseBundleName, BuildDeleteRequest, BuildDiff, BuildDiffGroup, BuildInfo, BuildPromotionRequest, BuildRetentionRequest, Project, ProjectBody, ProjectMember, ProjectMemberKind, GlobalRole, AccessPermission, AccessUser, MavenIndexer, PackageSettings, PropertySet, ReplicationConfig, RepoLayout, RepositoryConfig, RepositoryExportRequest, Stage, StorageTreeNode } from "../api/types";
import { defaultLayout } from "../repositories/editorModel";
import { isBuiltInLayout } from "../settings/configModel";
import { wildcardMatcher, wildcardRegExp } from "../search/model";
import { AqlParseError, parseAql, runAql, type AqlRow } from "./aql";
import { groupPackages, packageIndexPage, recentReleases } from "./packages";
import type { RegistryPolicy } from "../api/registryPolicy";
import { keyHandlers, resetKeyState } from "./keys";
import { logHandlers, resetLogState } from "./logs";
import { monitoringHandlers, resetMonitoringState } from "./monitoring";
import { resetTransfersState, transfersHandlers } from "./transfers";
import { applyMaintenancePatch, maintenanceHandlers, maintenanceXml, resetMaintenanceState } from "./maintenance";
import { cleanupHandlers, resetCleanupState } from "./cleanup";
import { resetWebhookState, webhookHandlers } from "./webhooks";
import { hubHandlers } from "./hub";
import {
  mockBuildArtifacts,
  mockBuildData,
  mockBuilds,
  mockContent,
  mockFederationDeployments,
  mockFederationStates,
  mockFiles,
  mockIndexer,
  mockLayouts,
  mockGroups,
  mockRoles,
  mockAccessPermissions,
  mockLockedUsers,
  mockPackageSettings,
  mockGeneral,
  mockMail,
  mockProxies,
  mockPropertySets,
  mockPrincipalPermissions,
  mockProperties,
  mockProjects,
  mockEnvironments,
  mockProjectEnvironments,
  mockEnvironmentsInUse,
  mockRepoShares,
  mockRepoSizes,
  mockStorageTreeNode,
  mockPypi,
  mockReleaseBundles,
  mockReceivedBundles,
  mockBundleVersions,
  mockBundleDetails,
  mockReceivedArtifacts,
  mockPromotions,
  mockLifecycles,
  mockStages,
  mockEvidence,
  type MockEvidence,
  versionKey,
  mockReplicationStatus,
  mockRepoActivity,
  mockRepos,
  mockStorage,
  mockStats,
  mockStorageInfo,
  mockTasks,
  mockTokens,
  mockTokenDefaultExpiry,
  mockTrash,
  mockTrashProperties,
  mockUpstream,
  mockUser,
  mockUsers,
  mockProjectAdminRole,
  mockProjectMembers,
  mockProjectRoles,
  toSummary,
} from "./data";

/** Facts of a searched file (`X-Result-Detail: info`); stable per file. */
function mockFileInfo(origin: string, uri: string, index: number) {
  const [repo, ...rest] = uri.replace(/^.*\/api\/storage\//, "").split("/");
  const path = `/${rest.join("/")}`;
  const modified = new Date(Date.UTC(2026, 10, 20 - index, 9, 30)).toISOString();
  return {
    repo,
    path,
    size: String(1024 * (rest.join("/").length + 1)),
    created: modified,
    lastModified: modified,
    downloadUri: `${origin}/artifactory/${repo}${path}`,
  };
}

/** Entries inside the mock jars, for the archive search (task 4.2). */
const mockArchiveEntries: Record<string, string[]> = {
  "libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar": ["META-INF/MANIFEST.MF", "org/acme/demo/Main.class", "org/acme/demo/Util.class"],
  "libs-release-local/com/example-1.0.jar": ["META-INF/MANIFEST.MF", "com/example/Example.class"],
};

/** Stored files and folders outside the trash can (`<repo>/<path>`), for the advanced searches. */
const searchableItems = () =>
  Object.keys(state.storage).filter((k) => !k.endsWith("/") && !k.startsWith(`${TRASH}/`));
const searchableFiles = () => searchableItems().filter((k) => !state.storage[k]?.children);

/** A file of the mock storage as an AQL item row. */
function fileRow(key: string) {
  const item = state.storage[key];
  const segs = item.path.split("/").filter(Boolean);
  return {
    repo: item.repo,
    path: segs.slice(0, -1).join("/") || ".",
    name: segs[segs.length - 1],
    type: "file" as const,
    size: Number(item.size ?? 0),
    created: item.created,
    modified: item.lastModified ?? item.created,
    properties: Object.entries(state.properties[key] ?? {}).flatMap(([k, vs]) => vs.map((value) => ({ key: k, value }))),
  };
}

/** The packages of the mock storage, within the `repos` scope of `url` (Arsenal's package index). */
function mockPackages(url: URL) {
  const only = url.searchParams.get("repos")?.split(",").filter(Boolean);
  const repos = state.repos.filter((r) => !only || only.includes(r.key)).map(toSummary);
  return groupPackages(searchableFiles().map(fileRow), repos);
}

/** A `{results}` body of storage URIs plus the item's own facts (`X-Result-Detail: info`). */
function advancedResults(url: URL, keys: string[], extra: (key: string) => Record<string, unknown> = () => ({})) {
  const repos = url.searchParams.get("repos")?.split(",").filter(Boolean);
  return HttpResponse.json({
    results: keys
      .filter((k) => !repos || repos.includes(k.split("/")[0]))
      .map((k) => {
        const item = state.storage[k];
        const [repo, ...rest] = k.split("/");
        return {
          uri: `${url.origin}/artifactory/api/storage/${k}`,
          repo,
          path: `/${rest.join("/")}`,
          ...(item?.size ? { size: item.size } : {}),
          ...(item?.created ? { created: item.created } : {}),
          ...(item?.lastModified ? { lastModified: item.lastModified } : {}),
          ...extra(k),
        };
      }),
  });
}

const lastDownloaded = (key: string) => {
  const at = mockStats[key]?.lastDownloaded;
  return at ? new Date(at).toISOString() : undefined;
};
const inRange = (iso: string | undefined, from: number, to: number) => {
  const at = iso ? Date.parse(iso) : NaN;
  return Number.isFinite(at) && at >= from && at <= to;
};
const rangeOf = (url: URL) => ({
  from: Number(url.searchParams.get("from") ?? -Infinity) || -Infinity,
  to: Number(url.searchParams.get("to") ?? Infinity) || Infinity,
});

/** Maven coordinates of `<group path>/<artifact>/<version>/<artifact>-<version>[-classifier].<ext>`. */
function gavcOf(key: string) {
  const segs = key.split("/").slice(1);
  if (segs.length < 4) return undefined;
  const [file, v, a] = [segs.at(-1)!, segs.at(-2)!, segs.at(-3)!];
  const stem = `${a}-${v}`;
  if (!file.startsWith(stem)) return undefined;
  const rest = file.slice(stem.length);
  const m = /^(?:-([^.]+))?\./.exec(rest);
  return m ? { g: segs.slice(0, -3).join("."), a, v, c: m[1] ?? "" } : undefined;
}

const err = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });

/** The version of `<name>/<version>`, or a 404 answer. */
const exportPhaseOf = (e: ReleaseBundleExportStatus | undefined) => (e?.status ?? "").toUpperCase();

function findVersion(params: { name?: unknown; version?: unknown }): { key: string; record: ReleaseBundleRecord } | Response {
  const name = String(params.name ?? "");
  const version = String(params.version ?? "");
  const record = state.bundleVersions[name]?.find((v) => v.release_bundle_version === version);
  return record ? { key: versionKey(name, version), record } : err(404, `Release bundle ${name} version ${version} not found`);
}

/** A build of the project (none = any project, like the default list of this mock). */
const findBuild = (name: string, project?: string) => state.builds.find((b) => b.name === name && (!project || b.projectKey === project));

/** What changed from run `base` to run `info` (artifacts and dependencies by name/id, properties by key). */
function mockBuildDiff(info: BuildInfo, base: BuildInfo): BuildDiff {
  type F = { name?: string; id?: string; sha1?: string };
  const files = (r: BuildInfo, k: "artifacts" | "dependencies") =>
    new Map((r.modules ?? []).flatMap((m) => (m[k] ?? []) as F[]).map((f) => [f.name ?? f.id ?? "", f] as const));
  const group = (now: Map<string, F>, then: Map<string, F>): BuildDiffGroup => ({
    new: [...now].filter(([n]) => !then.has(n)).map(([n, f]) => ({ name: n, sha1: f.sha1, status: "new" })),
    updated: [...now]
      .filter(([n, f]) => then.has(n) && then.get(n)?.sha1 !== f.sha1)
      .map(([n, f]) => ({ name: n, sha1: f.sha1, diffSha1: then.get(n)?.sha1, status: "updated" })),
    removed: [...then].filter(([n]) => !now.has(n)).map(([n, f]) => ({ name: n, sha1: f.sha1, status: "removed" })),
    unchanged: [...now].filter(([n, f]) => then.get(n)?.sha1 === f.sha1).map(([n]) => ({ name: n, status: "unchanged" })),
  });
  const [p, q] = [info.properties ?? {}, base.properties ?? {}];
  return {
    artifacts: group(files(info, "artifacts"), files(base, "artifacts")),
    dependencies: group(files(info, "dependencies"), files(base, "dependencies")),
    properties: {
      new: Object.keys(p).filter((k) => !(k in q)).map((k) => ({ key: k, value: p[k], status: "new" })),
      updated: Object.keys(p).filter((k) => k in q && q[k] !== p[k]).map((k) => ({ key: k, value: p[k], diffValue: q[k], status: "updated" })),
      removed: Object.keys(q).filter((k) => !(k in p)).map((k) => ({ key: k, value: q[k], status: "removed" })),
      unchanged: [],
    },
  };
}

/** A repository target that does not exist is refused (like REQ-SECURITY-022). */
function permissionProblem(resources: NonNullable<AccessPermission["resources"]>): string | undefined {
  const keys = Object.keys(resources.artifact?.targets ?? {});
  const unknown = keys.find((k) => !["ANY", "ANY LOCAL", "ANY REMOTE"].includes(k) && !state.repos.some((r) => r.key === k));
  return unknown ? `Repository '${unknown}' does not exist` : undefined;
}

/** Mutable mock state so mutations are visible to follow-up reads. */
const MOCK_SYSTEM_SECURITY = `<?xml version="1.0" encoding="UTF-8"?>
<security xmlns="http://artifactory.jfrog.org/xsd/3.1.0">
  <anonAccessEnabled>false</anonAccessEnabled>
  <hideUnauthorizedResources>true</hideUnauthorizedResources>
  <buildGlobalBasicReadAllowed>false</buildGlobalBasicReadAllowed>
  <passwordSettings><encryptionPolicy>supported</encryptionPolicy></passwordSettings>
</security>`;
const MOCK_PASSWORD_POLICY = { length: 8, uppercase: 1, lowercase: 1, digit: 1, special_char: 0 };

export const state = {
  signedIn: true,
  refreshable: false,
  isAdmin: true,
  /** Behind the Indentia gateway: POST /api/v1/auth/sso/gate signs in. */
  gate: false,
  /** The trash can exists: deletes from local repositories move items there. */
  trashEnabled: true,
  /** `<urlBase>` of the system configuration ("" = not set). */
  urlBase: "https://arsenal.example.test",
  tokens: [...mockTokens],
  /** Token values by id, for revoke by value (task 5.4); seeded ones are `value-<id>`. */
  tokenValues: Object.fromEntries(mockTokens.map((t) => [t.token_id, `value-${t.token_id}`])) as Record<string, string>,
  tokenSeq: mockTokens.length,
  /** `null` = the default expiry call fails. */
  tokenDefaultExpiry: mockTokenDefaultExpiry as number | null,
  /** Last `POST /access/api/v1/tokens` body. */
  lastTokenRequest: undefined as Record<string, unknown> | undefined,
  /** The signed-in user's password (task 5.5); changed by changePassword. */
  password: "password",
  /** Last changePassword body. */
  lastPasswordChange: undefined as Record<string, unknown> | undefined,
  /** Password expiration policy; `null` = the call fails. */
  passwordExpirationPolicy: { enabled: true, passwordMaxAge: 90, notifyByEmail: true } as Record<string, unknown> | null,
  /** Repository configs; changed by deletes. */
  repos: structuredClone(mockRepos),
  registryPolicies: new Map<string, RegistryPolicy>(),
  /** SHA-256 values calculated through `POST /artifactory/api/checksum/sha256`, keyed `<repo>/<path>`. */
  sha256: {} as Record<string, string>,
  /** Item properties, keyed `<repo>/<path>`; changed by PUT/DELETE `?properties` and PATCH metadata. */
  properties: structuredClone({ ...mockProperties, ...mockTrashProperties }),
  /** Stored items, keyed `<repo>/<path>` (repository roots `<repo>/`); changed by copy, move and delete. */
  storage: structuredClone({ ...mockStorage, ...mockTrash }),
  /** Stored file contents (`GET /artifactory/<repo>/<path>`). */
  content: structuredClone(mockContent),
  /** Repositories a reindex was requested for. */
  reindexed: [] as string[],
  /** Federation calls made: `configSync:<key>`, `fullSync:<key>`, `forceFullSync:<key>`. */
  federationCalls: [] as string[],
  /** Federation monitoring per repository (task 3.6); changed by priority, replay, delete and reconnect. */
  fedMonitor: structuredClone(mockFederationStates),
  /** Remote deployments of `GET /artifactory/api/federation/state`. */
  fedDeployments: structuredClone(mockFederationDeployments),
  /** Last replication runs per repository (task 3.7); Run now marks them running. */
  replicationStatus: structuredClone(mockReplicationStatus),
  /** This site's global replication switch. */
  replicationBlock: { blockPushReplications: false, blockPullReplications: false },
  /** Replication calls made: `create:<key>`, `update:<key>`, `delete:<key>[:<url>]`, `multiple:<key>`, `run:<key>`, `block:push,pull`, … */
  replicationCalls: [] as string[],
  /** Descriptor sections of the system configuration (task 3.8); changed by PATCH. */
  layouts: structuredClone(mockLayouts),
  propertySets: structuredClone(mockPropertySets),
  indexer: structuredClone(mockIndexer),
  packageSettings: structuredClone(mockPackageSettings),
  /** General settings of the descriptor (task 9.1); trash can on/off is `trashEnabled`, the replication block `replicationBlock`. */
  general: structuredClone(mockGeneral),
  /** Mail server of the descriptor (task 9.5); changed by PATCH. */
  mail: structuredClone(mockMail),
  /** Recipients of `POST /api/v1/admin/smtp/test`. */
  smtpTests: [] as string[],
  /** When set, the mail server refuses test mail with this reply (502). */
  smtpRefusal: "" as string,
  /** Outbound proxies of the descriptor (task 9.3); changed by PATCH. */
  proxies: structuredClone(mockProxies),
  /** Bodies of `PUT …/system/configuration/baseUrl`. */
  baseUrlCalls: [] as string[],
  /** Bodies of `PATCH …/system/configuration`, parsed. */
  configPatches: [] as Record<string, unknown>[],
  /** Maven indexer runs (`POST …/api/maven`): the `repos` query of each. */
  indexerRuns: [] as string[],
  /** Repositories whose layout was restored. */
  restoredLayouts: [] as string[],
  /** Background tasks (task 3.9); an export or import adds a finished one. */
  tasks: structuredClone(mockTasks),
  /** Import and export calls made: `export:<repo>:<path>[:m]...`, `import:<repo|*>:<path>` (task 3.9). */
  transferCalls: [] as string[],
  /** Users (task 5.1); changed by PUT, PATCH, DELETE and the password calls. */
  users: structuredClone(mockUsers),
  /** Names of locked-out users. */
  lockedUsers: [...mockLockedUsers],
  /** Passwords set through PUT (create) or `…/password`, by user. */
  passwords: {} as Record<string, string>,
  /** Users list page size (the real default is 1000), to exercise the cursor. */
  usersPageSize: 1000,
  /** User calls made: `expire:<name>`, `unlock:<name>`, `expireAll`, `unexpireAll`, `unlockAll`, `groups:<name>:+a,-b`. */
  userCalls: [] as string[],
  /** Groups (task 5.2); changed by POST, PATCH and DELETE. */
  groups: structuredClone(mockGroups),
  /** Groups list page size, to exercise the cursor. */
  groupsPageSize: 1000,
  /** Groups whose details answer 500 (to show a row that could not be read). */
  brokenGroups: [] as string[],
  /** Group calls made: `patch:<name>:<fields>`, `members:<name>:+a,-b`. */
  groupCalls: [] as string[],
  /** Global roles (task 5.6); changed by POST, PUT and DELETE. */
  roles: structuredClone(mockRoles),
  /** Role calls made: `post:<name>`, `put:<name>`, `delete:<name>`. */
  roleCalls: [] as string[],
  /** Permissions (task 5.3); changed by POST, PUT/DELETE of a resource type and DELETE. */
  permissions: structuredClone(mockAccessPermissions),
  /** Permissions list page size, to exercise the cursor. */
  permissionsPageSize: 1000,
  /** `false`: the access service answers 404 for permissions (read-only fallback). */
  permissionsServed: true,
  /** Permissions whose details answer 500. */
  brokenPermissions: [] as string[],
  /** Permission calls made: `post:<name>`, `put:<name>:<type>`, `delete:<name>:<type>`, `delete:<name>`. */
  permissionCalls: [] as string[],
  /** Security settings (task 5.7). `null` = the call fails. */
  systemSecurity: MOCK_SYSTEM_SECURITY as string | null,
  passwordPolicy: { ...MOCK_PASSWORD_POLICY } as Record<string, unknown> | null,
  accessLockPolicy: { enabled: true, max_login_attempts: 5 } as Record<string, unknown> | null,
  classicLockPolicy: { enabled: true, loginAttempts: 4 } as Record<string, unknown> | null,
  basicAuthentication: { basic_authentication_enabled: true } as unknown,
  /** Security setting calls made: `patch-policy:<json>`, `put-expiry:<json>`. */
  securityCalls: [] as string[],
  /** Projects (task 6.1); changed by POST, PUT and DELETE. */
  projects: structuredClone(mockProjects) as Project[],
  /** Repositories whose project lookup answers 500. */
  brokenRepoLookups: [] as string[],
  /** Project calls made: `post:<key>`, `put:<key>:<fields>`, `delete:<key>`. */
  projectCalls: [] as string[],
  /** Project members (task 6.2) by project key; changed by PUT and DELETE. */
  projectMembers: structuredClone(mockProjectMembers) as Record<string, Record<ProjectMemberKind, ProjectMember[]>>,
  /** Each project's own roles (task 6.2); the global roles and the admin role are added to every list. */
  projectRoles: structuredClone(mockProjectRoles),
  /** Projects whose member or role lists answer 500. */
  brokenProjectLists: [] as string[],
  /** Member and role calls made: `put-users:<project>:<name>:<roles>`, `delete-groups:<project>:<name>`, `post-role:<project>:<name>`, ... */
  projectMemberCalls: [] as string[],
  /** Repository shares (task 6.3) by repository key. */
  repoShares: structuredClone(mockRepoShares),
  /** Assignment and sharing calls made: `attach:<repo>:<project>`, `detach:<repo>`, `share:<repo>:<project>:read|annotate`, `unshare:<repo>:<project>`. */
  sharingCalls: [] as string[],
  /** Global environments (task 6.4) in their order; changed by POST, rename and DELETE. */
  environments: [...mockEnvironments],
  /** Each project's own environments by project key. */
  projectEnvironments: structuredClone(mockProjectEnvironments),
  /** Lists that answer 500: `global` or a project key. */
  brokenEnvironments: [] as string[],
  /** Environment calls made: `post:<scope>:<name>`, `rename:<scope>:<from>:<to>`, `delete:<scope>:<name>` (scope `global` or a project key). */
  environmentCalls: [] as string[],
  /** Builds (task 7.1) with their runs; changed by PUT, delete, rename and retention. */
  builds: structuredClone(mockBuildData),
  /** Build lists that answer 500: `list:` (default), `list:<project>`, `runs:<name>`, `run:<name>/<number>`. */
  brokenBuilds: [] as string[],
  /** Failing release bundle calls (task 8.1): `names`, `received`, `groups`, `records:<name>`, `latest:<name>`. */
  brokenBundles: [] as string[],
  /** Versions of each release bundle; `POST /lifecycle/api/v2/release_bundle` adds to them (task 8.2). */
  bundleVersions: structuredClone(mockBundleVersions),
  /** Release bundles created here (`/names`); the wizard adds new ones. */
  releaseBundles: structuredClone(mockReleaseBundles) as ReleaseBundleName[],
  /** Create calls made: `create:<name>/<version>:<source_type>[:<project>][:key=<name>]`. */
  bundleCalls: [] as string[],
  /** Version detail (task 8.3) by `<name>/<version>`. */
  bundleDetails: structuredClone(mockBundleDetails),
  /** Promotions by `<name>/<version>`, oldest first; rollback adds one. */
  promotions: structuredClone(mockPromotions),
  /** Promotable stages of the global lifecycle (`""`) and of each project (task 8.4). */
  lifecycles: structuredClone(mockLifecycles),
  /** Failing stages board calls: `lifecycle`, `promotions:<name>`; stages admin (task 8.6): `stages`, `stage:<name>`, `patch-lifecycle`. */
  brokenStages: [] as string[],
  /** Stages (task 8.6); create, edit and delete change them. */
  stages: structuredClone(mockStages),
  /** Stage admin calls: `post:<scope>:<name>[:<category>]`, `patch:<name>:<repos,…>`, `delete:<name>`, `lifecycle:<scope>:<stages,…>` (scope `global` or a project key). */
  stageCalls: [] as string[],
  /** Status of each promotion by `created_millis`; `promotionGateFails` names a gate that fails the next promotions. */
  promotionStatuses: {} as Record<string, PromotionStatus>,
  promotionGateFails: undefined as string | undefined,
  /** Failing version page calls: `version:`, `status:`, `signature:`, `promotions:`, `received:` + `<name>/<version>`. */
  brokenVersion: [] as string[],
  /** Version page calls made: `tag:<name>/<version>:<tag>`, `untag:…`, `patch:…:set=<keys>|delete=<keys>`, `delete:…`, `rollback:…:<from>`. */
  versionCalls: [] as string[],
  /** Exports by `<name>/<version>` (task 8.5); `IN_PROGRESS` turns COMPLETED on the next status call. */
  bundleExports: {} as Record<string, ReleaseBundleExportStatus>,
  /** Versions whose next export fails, and failing export status calls (`<name>/<version>`). */
  failingExports: [] as string[],
  brokenExports: [] as string[],
  /** Export and import calls made: `export:<name>/<version>:<mappings>`, `delete-export:…`, `import:<bytes>[:<project>]`. */
  exportCalls: [] as string[],
  /** The last create request body. */
  lastBundleRequest: undefined as ReleaseBundleCreateRequest | undefined,
  /** Signing key pairs; `brokenKeys` makes the list answer 500. */
  keyPairs: [
    { pairName: "release-gpg", pairType: "GPG", alias: "release" },
    { pairName: "release-rsa", pairType: "RSA", alias: "rsa" },
  ] as KeyPair[],
  brokenKeys: false,
  /** Evidence (task 8.7); delete removes records. */
  evidence: structuredClone(mockEvidence) as MockEvidence[],
  /** Failing evidence calls: `subject`, `search`, `entity`, `id`, `graphql`, `delete`. */
  brokenEvidence: [] as string[],
  /** Evidence calls made: `subject:<repo>/<path>`, `search:<query>`, `entity:<type>:<id>[:<project>]`, `graphql:<name>/<version>`, `delete:<id>`. */
  evidenceCalls: [] as string[],
  /** Build calls made: `put:<name>/<number>[:<project>]`, `delete:<name>:<numbers>[:artifacts][:all]`, `rename:<from>:<to>`, `retention:<name>:<count>[:artifacts]`. */
  buildCalls: [] as string[],
};
/**
 * `signedIn`: the access cookie is valid. `refreshable`: a refresh cookie is
 * present, so `/api/v1/auth/refresh` renews the session.
 */
export function resetMockState(signedIn = true, refreshable = false) {
  resetWebhookState();
  resetWorkspace();
  resetOperations();
  resetKeyState();
  resetLogState();
  resetMonitoringState();
  resetTransfersState();
  resetMaintenanceState();
  resetCleanupState();
  state.signedIn = signedIn;
  state.refreshable = refreshable;
  state.isAdmin = true;
  state.gate = false;
  state.trashEnabled = true;
  state.urlBase = "https://arsenal.example.test";
  state.tokens = [...mockTokens];
  state.tokenValues = Object.fromEntries(mockTokens.map((t) => [t.token_id, `value-${t.token_id}`]));
  state.tokenSeq = mockTokens.length;
  state.tokenDefaultExpiry = mockTokenDefaultExpiry;
  state.lastTokenRequest = undefined;
  state.password = "password";
  state.lastPasswordChange = undefined;
  state.passwordExpirationPolicy = { enabled: true, passwordMaxAge: 90, notifyByEmail: true };
  state.repos = structuredClone(mockRepos);
  state.registryPolicies.clear();
  state.sha256 = {};
  state.properties = structuredClone({ ...mockProperties, ...mockTrashProperties });
  state.storage = structuredClone({ ...mockStorage, ...mockTrash });
  state.content = structuredClone(mockContent);
  state.reindexed = [];
  state.federationCalls = [];
  state.fedMonitor = structuredClone(mockFederationStates);
  state.fedDeployments = structuredClone(mockFederationDeployments);
  state.replicationStatus = structuredClone(mockReplicationStatus);
  state.replicationBlock = { blockPushReplications: false, blockPullReplications: false };
  state.replicationCalls = [];
  state.layouts = structuredClone(mockLayouts);
  state.propertySets = structuredClone(mockPropertySets);
  state.proxies = structuredClone(mockProxies);
  state.indexer = structuredClone(mockIndexer);
  state.packageSettings = structuredClone(mockPackageSettings);
  state.general = structuredClone(mockGeneral);
  state.mail = structuredClone(mockMail);
  state.smtpTests = [];
  state.smtpRefusal = "";
  state.baseUrlCalls = [];
  state.configPatches = [];
  state.indexerRuns = [];
  state.restoredLayouts = [];
  state.tasks = structuredClone(mockTasks);
  state.transferCalls = [];
  state.users = structuredClone(mockUsers);
  state.lockedUsers = [...mockLockedUsers];
  state.passwords = {};
  state.usersPageSize = 1000;
  state.userCalls = [];
  state.groups = structuredClone(mockGroups);
  state.groupsPageSize = 1000;
  state.brokenGroups = [];
  state.groupCalls = [];
  state.roles = structuredClone(mockRoles);
  state.roleCalls = [];
  state.permissions = structuredClone(mockAccessPermissions);
  state.permissionsPageSize = 1000;
  state.permissionsServed = true;
  state.brokenPermissions = [];
  state.permissionCalls = [];
  state.systemSecurity = MOCK_SYSTEM_SECURITY;
  state.passwordPolicy = { ...MOCK_PASSWORD_POLICY };
  state.accessLockPolicy = { enabled: true, max_login_attempts: 5 };
  state.classicLockPolicy = { enabled: true, loginAttempts: 4 };
  state.basicAuthentication = { basic_authentication_enabled: true };
  state.securityCalls = [];
  state.projects = structuredClone(mockProjects);
  state.brokenRepoLookups = [];
  state.projectCalls = [];
  state.projectMembers = structuredClone(mockProjectMembers) as typeof state.projectMembers;
  state.projectRoles = structuredClone(mockProjectRoles);
  state.brokenProjectLists = [];
  state.projectMemberCalls = [];
  state.repoShares = structuredClone(mockRepoShares);
  state.sharingCalls = [];
  state.environments = [...mockEnvironments];
  state.projectEnvironments = structuredClone(mockProjectEnvironments);
  state.brokenEnvironments = [];
  state.environmentCalls = [];
  state.builds = structuredClone(mockBuildData);
  state.brokenBuilds = [];
  state.brokenBundles = [];
  state.buildCalls = [];
  state.bundleVersions = structuredClone(mockBundleVersions);
  state.releaseBundles = structuredClone(mockReleaseBundles);
  state.bundleCalls = [];
  state.lastBundleRequest = undefined;
  state.bundleDetails = structuredClone(mockBundleDetails);
  state.promotions = structuredClone(mockPromotions);
  state.lifecycles = structuredClone(mockLifecycles);
  state.brokenStages = [];
  state.stages = structuredClone(mockStages);
  state.stageCalls = [];
  state.promotionStatuses = {};
  state.promotionGateFails = undefined;
  state.brokenVersion = [];
  state.versionCalls = [];
  state.bundleExports = {};
  state.failingExports = [];
  state.brokenExports = [];
  state.exportCalls = [];
  state.keyPairs = [
    { pairName: "release-gpg", pairType: "GPG", alias: "release" },
    { pairName: "release-rsa", pairType: "RSA", alias: "rsa" },
  ];
  state.brokenKeys = false;
  state.evidence = structuredClone(mockEvidence);
  state.brokenEvidence = [];
  state.evidenceCalls = [];
}

/** The environment list of a scope (`undefined` = global), or an error answer. */
function environmentList(project?: string): string[] | Response {
  if (project === undefined) return state.environments;
  if (!state.projects.some((p) => p.project_key === project)) return err(404, `Project '${project}' not found`);
  return (state.projectEnvironments[project] ??= []);
}
const allEnvironments = () => [...state.environments, ...Object.values(state.projectEnvironments).flat()];
const ENV_NAME = /^[A-Za-z][A-Za-z0-9_-]{0,31}$/;

/** Checks a new environment name of a scope; an error answer or `undefined`. */
function environmentRefusal(name: string, project: string | undefined, except?: string): Response | undefined {
  if (!state.isAdmin) return err(403, "Only an administrator can change environments");
  if (!name) return err(400, "name is required");
  if (!ENV_NAME.test(name)) return err(400, `Invalid environment name '${name}'`);
  if (project && !name.startsWith(`${project}-`)) return err(400, `A project environment name must start with '${project}-'`);
  if (allEnvironments().some((e) => e !== except && e.toLowerCase() === name.toLowerCase())) return err(409, `Environment '${name}' already exists`);
  return undefined;
}

const environmentHandlers = (prefix: string, projectOf: (params: Record<string, unknown>) => string | undefined) => [
  http.get(`${prefix}`, ({ params }) => {
    const project = projectOf(params);
    const list = environmentList(project);
    if (list instanceof Response) return list;
    if (state.brokenEnvironments.includes(project ?? "global")) return err(500, "Could not read the environments");
    return HttpResponse.json(list.map((name) => ({ name })));
  }),
  http.post(`${prefix}`, async ({ params, request }) => {
    const project = projectOf(params);
    const list = environmentList(project);
    if (list instanceof Response) return list;
    const name = String(((await request.json()) as { name?: string }).name ?? "").trim();
    const refused = environmentRefusal(name, project);
    if (refused) return refused;
    list.push(name);
    state.environmentCalls.push(`post:${project ?? "global"}:${name}`);
    return new HttpResponse(null, { status: 201 });
  }),
  http.post(`${prefix}/:name/rename`, async ({ params, request }) => {
    const project = projectOf(params);
    const list = environmentList(project);
    if (list instanceof Response) return list;
    const from = String(params.name);
    const i = list.indexOf(from);
    if (i < 0) return err(404, `Environment '${from}' not found`);
    const to = String(((await request.json()) as { new_name?: string }).new_name ?? "").trim();
    const refused = environmentRefusal(to, project, from);
    if (refused) return refused;
    list[i] = to;
    state.environmentCalls.push(`rename:${project ?? "global"}:${from}:${to}`);
    return new HttpResponse(null, { status: 200 });
  }),
  http.delete(`${prefix}/:name`, ({ params }) => {
    const project = projectOf(params);
    const list = environmentList(project);
    if (list instanceof Response) return list;
    const name = String(params.name);
    const i = list.indexOf(name);
    if (i < 0) return err(404, `Environment '${name}' not found`);
    if (!state.isAdmin) return err(403, "Only an administrator can change environments");
    if (mockEnvironmentsInUse.includes(name)) return err(409, `Environment '${name}' is used by repositories`);
    list.splice(i, 1);
    state.environmentCalls.push(`delete:${project ?? "global"}:${name}`);
    return new HttpResponse(null, { status: 204 });
  }),
];

/** Roles usable in a project: the global roles, the project admin role and the project's own (task 6.2). */
function projectRolesOf(key: string): GlobalRole[] {
  return [...state.roles, mockProjectAdminRole, ...(state.projectRoles[key] ?? [])];
}

// --- system configuration descriptor (task 3.8) ---


const xmlEsc = (v: string) => v.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const tag = (name: string, v: string | boolean) => `<${name}>${xmlEsc(String(v))}</${name}>`;
const section = (name: string, values: Record<string, string | number | boolean>) =>
  `  <${name}>${Object.entries(values).map(([k, v]) => tag(k, String(v))).join("")}</${name}>`;

function descriptorXml(): string {
  const layouts = state.layouts
    .map(
      (l: RepoLayout) =>
        `    <repoLayout>${tag("name", l.name)}${tag("artifactPathPattern", l.artifactPathPattern)}${tag("distinctiveDescriptorPathPattern", l.distinctiveDescriptorPathPattern)}${
          l.descriptorPathPattern ? tag("descriptorPathPattern", l.descriptorPathPattern) : ""
        }${tag("folderIntegrationRevisionRegExp", l.folderIntegrationRevisionRegExp)}${tag("fileIntegrationRevisionRegExp", l.fileIntegrationRevisionRegExp)}</repoLayout>`,
    )
    .join("\n");
  const sets = state.propertySets
    .map(
      (ps: PropertySet) =>
        `    <propertySet>${tag("name", ps.name)}${tag("visible", ps.visible)}<properties>${ps.properties
          .map(
            (p) =>
              `<property>${tag("name", p.name)}<predefinedValues>${p.predefinedValues
                .map((v) => `<predefinedValue>${tag("value", v.value)}${tag("defaultValue", v.defaultValue)}</predefinedValue>`)
                .join("")}</predefinedValues>${tag("closedPredefinedValues", p.closedPredefinedValues)}${tag("multipleChoice", p.multipleChoice)}</property>`,
          )
          .join("")}</properties></propertySet>`,
    )
    .join("\n");
  const ix = state.indexer;
  const pkgs = Object.entries(state.packageSettings)
    .map(([type, sw]) => `    <${type}>${Object.entries(sw).map(([k, v]) => tag(k, v)).join("")}</${type}>`)
    .join("\n");
  return [
    `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>`,
    `<config xmlns="http://arsenal.example.test/xsd/config">`,
    `  <urlBase>${xmlEsc(state.urlBase)}</urlBase>`,
    `  ${tag("serverName", state.general.serverName)}${tag("dateFormat", state.general.dateFormat)}${tag("fileUploadMaxSizeMb", String(state.general.fileUploadMaxSizeMb))}${tag("offlineMode", state.general.offlineMode)}${tag("logo", state.general.logo)}`,
    section("folderDownloadConfig", state.general.folderDownload),
    section("trashcanConfig", { enabled: state.trashEnabled, ...state.general.trashcan }),
    section("systemMessageConfig", state.general.systemMessage),
    section("loginMessageConfig", state.general.loginMessage),
    section("replicationsConfig", state.replicationBlock),
    `  <indexer>${tag("enabled", ix.enabled)}${tag("cronExp", ix.cronExp)}<includedRepositories>${ix.includedRepositories
      .map((r) => tag("repositoryRef", r))
      .join("")}</includedRepositories></indexer>`,
    mailXml(),
    maintenanceXml(),
    `  <proxies>`,
    ...state.proxies.map(
      (p) =>
        `    <proxy>${tag("key", p.key)}${tag("host", p.host)}${tag("port", String(p.port))}${p.username ? tag("username", p.username) : ""}${
          p.password ? tag("password", "AM.encrypted") : ""
        }${p.ntHost ? tag("ntHost", p.ntHost) : ""}${p.domain ? tag("domain", p.domain) : ""}${p.redirectedToHosts ? tag("redirectedToHosts", p.redirectedToHosts) : ""}${tag("defaultProxy", p.defaultProxy)}</proxy>`,
    ),
    `  </proxies>`,
    `  <repoLayouts>`,
    layouts,
    `  </repoLayouts>`,
    `  <propertySets>`,
    sets,
    `  </propertySets>`,
    `  <packageSettings>`,
    pkgs,
    `  </packageSettings>`,
    `</config>`,
  ].join("\n");
}

function mailXml(): string {
  const { password, artifactoryUrl, ...rest } = state.mail;
  return `  <mailServer>${Object.entries(rest).map(([k, v]) => tag(k, String(v))).join("")}${password ? tag("password", "AM.encrypted") : ""}${
    artifactoryUrl ? tag("artifactoryUrl", artifactoryUrl) : ""
  }</mailServer>`;
}

type Patch = Record<string, unknown>;
const isObj = (v: unknown): v is Patch => typeof v === "object" && v !== null && !Array.isArray(v);

/** The `proxies` part of a merge patch (task 9.3): removal refused while a repository uses the proxy. */
function applyProxiesPatch(patch: Patch): string | undefined {
  const next = structuredClone(state.proxies);
  for (const [key, v] of Object.entries(patch)) {
    if (v === null) {
      const users = state.repos.filter((r) => r.proxy === key).map((r) => r.key);
      if (users.length > 0) return `Proxy '${key}' is used by: ${users.join(", ")}`;
      const at = next.findIndex((p) => p.key === key);
      if (at >= 0) next.splice(at, 1);
      continue;
    }
    if (!isObj(v)) continue;
    let p = next.find((x) => x.key === key);
    if (!p) {
      p = { key, host: "", port: 0, username: "", password: "", ntHost: "", domain: "", redirectedToHosts: "", defaultProxy: false };
      next.push(p);
    }
    for (const f of ["host", "username", "password", "ntHost", "domain", "redirectedToHosts"] as const) {
      if (v[f] === null) p[f] = "";
      else if (typeof v[f] === "string") p[f] = v[f] as string;
    }
    if (typeof v.port === "number") p.port = v.port;
    if (typeof v.defaultProxy === "boolean") p.defaultProxy = v.defaultProxy;
    if (!p.host) return `Proxy '${key}' needs a host`;
    if (!(p.port >= 1 && p.port <= 65535)) return `Proxy '${key}' needs a port between 1 and 65535`;
  }
  if (next.filter((p) => p.defaultProxy).length > 1) return "Only one proxy can be the system default";
  state.proxies = next;
  return undefined;
}

/** Apply a YAML (here: JSON) merge patch to the descriptor sections; answers the error message, if any. */
function applyConfigPatch(patch: Patch): string | undefined {
  const g = state.general;
  if (typeof patch.dateFormat === "string" && !patch.dateFormat.trim()) return "The date format cannot be empty";
  if (typeof patch.fileUploadMaxSizeMb === "number" && patch.fileUploadMaxSizeMb < 0) return "The upload size cannot be negative";
  for (const k of ["serverName", "dateFormat", "fileUploadMaxSizeMb", "offlineMode", "logo"] as const) {
    if (k in patch) (g as Record<string, unknown>)[k] = patch[k];
  }
  const merge = <T extends object>(into: T, v: unknown) => (isObj(v) ? Object.assign(into, v) : into);
  merge(g.folderDownload, patch.folderDownloadConfig);
  if (isObj(patch.trashcanConfig)) {
    const { enabled, ...rest } = patch.trashcanConfig;
    if (typeof enabled === "boolean") state.trashEnabled = enabled;
    merge(g.trashcan, rest);
  }
  merge(g.systemMessage, patch.systemMessageConfig);
  merge(g.loginMessage, patch.loginMessageConfig);
  merge(state.replicationBlock, patch.replicationsConfig);
  if (isObj(patch.mailServer)) {
    const next = { ...state.mail };
    for (const [k, v] of Object.entries(patch.mailServer)) {
      if (!(k in next)) continue;
      (next as Record<string, unknown>)[k] = v === null ? (k === "port" ? 25 : typeof next[k as keyof typeof next] === "boolean" ? false : "") : v;
    }
    if (next.enabled && !next.host) return "The mail server needs a host";
    if (next.tls && next.ssl) return "Choose STARTTLS or SSL, not both";
    state.mail = next;
  }
  if (isObj(patch.proxies)) {
    const problem = applyProxiesPatch(patch.proxies);
    if (problem) return problem;
  }
  const maintenanceProblem = applyMaintenancePatch(patch);
  if (maintenanceProblem) return maintenanceProblem;
  if (isObj(patch.repoLayouts)) {
    for (const [name, v] of Object.entries(patch.repoLayouts)) {
      if (v === null) {
        if (isBuiltInLayout(name)) return `The built-in layout '${name}' cannot be removed`;
        const users = state.repos.filter((r) => (r.repoLayoutRef ?? defaultLayout(String(r.packageType))) === name).map((r) => r.key);
        if (users.length > 0) return `Layout '${name}' is used by: ${users.join(", ")}`;
        state.layouts = state.layouts.filter((l) => l.name !== name);
      } else if (isObj(v)) {
        const at = state.layouts.findIndex((l) => l.name === name);
        const base: RepoLayout = at >= 0 ? state.layouts[at] : { name, artifactPathPattern: "", distinctiveDescriptorPathPattern: false, descriptorPathPattern: "", folderIntegrationRevisionRegExp: "", fileIntegrationRevisionRegExp: "" };
        const next = { ...base, ...(v as Partial<RepoLayout>), name };
        if (!next.artifactPathPattern) return `Layout '${name}' needs an artifact path pattern`;
        if (at >= 0) state.layouts[at] = next;
        else state.layouts.push(next);
      }
    }
  }
  if (isObj(patch.propertySets)) {
    for (const [name, v] of Object.entries(patch.propertySets)) {
      if (v === null) {
        state.propertySets = state.propertySets.filter((ps) => ps.name !== name);
        continue;
      }
      if (!isObj(v)) continue;
      let set = state.propertySets.find((ps) => ps.name === name);
      if (!set) {
        set = { name, visible: true, properties: [] };
        state.propertySets.push(set);
      }
      if (typeof v.visible === "boolean") set.visible = v.visible;
      if (isObj(v.properties)) {
        for (const [pname, pv] of Object.entries(v.properties)) {
          if (pv === null) {
            set.properties = set.properties.filter((p) => p.name !== pname);
            continue;
          }
          if (!isObj(pv)) continue;
          let prop = set.properties.find((p) => p.name === pname);
          if (!prop) {
            prop = { name: pname, closedPredefinedValues: false, multipleChoice: false, predefinedValues: [] };
            set.properties.push(prop);
          }
          if (typeof pv.closedPredefinedValues === "boolean") prop.closedPredefinedValues = pv.closedPredefinedValues;
          if (typeof pv.multipleChoice === "boolean") prop.multipleChoice = pv.multipleChoice;
          if (isObj(pv.predefinedValues)) {
            for (const [value, dv] of Object.entries(pv.predefinedValues)) {
              const existing = prop.predefinedValues.find((x) => x.value === value);
              if (dv === null) prop.predefinedValues = prop.predefinedValues.filter((x) => x.value !== value);
              else if (existing) existing.defaultValue = Boolean(isObj(dv) && dv.defaultValue);
              else prop.predefinedValues.push({ value, defaultValue: Boolean(isObj(dv) && dv.defaultValue) });
            }
          }
        }
      }
    }
  }
  if (isObj(patch.indexer)) state.indexer = { ...state.indexer, ...(patch.indexer as Partial<MavenIndexer>) };
  if (isObj(patch.packageSettings)) {
    const next: PackageSettings = structuredClone(state.packageSettings);
    for (const [type, sw] of Object.entries(patch.packageSettings)) if (isObj(sw)) next[type] = { ...next[type], ...(sw as Record<string, boolean>) };
    state.packageSettings = next;
  }
  return undefined;
}

/** Remove the backslash escapes of the `properties=` matrix parameter. */
const unescapeProp = (s: string) => s.replace(/\\(.)/g, "$1");
/** Split on `sep` not preceded by a backslash, keeping the escapes for the next level. */
const splitTop = (s: string, sep: string) => {
  const parts: string[] = [];
  let cur = "";
  for (let i = 0; i < s.length; i++) {
    if (s[i] === "\\" && i + 1 < s.length) cur += s[i] + s[++i];
    else if (s[i] === sep) {
      parts.push(cur);
      cur = "";
    } else cur += s[i];
  }
  parts.push(cur);
  return parts;
};
function parsePropertiesParam(param: string): Record<string, string[]> {
  const out: Record<string, string[]> = {};
  for (const pair of splitTop(param, ";").filter(Boolean)) {
    const [k = "", v = ""] = splitTop(pair, "=");
    out[unescapeProp(k)] = splitTop(v, ",").map((x) => unescapeProp(x));
  }
  return out;
}

/** `<repo>/<path>` of a stored item and, when `recursive`, of every stored item under it. */
function itemKeys(key: string, recursive: boolean): string[] {
  const folderKey = key.endsWith("/") ? key : `${key}/`;
  const all = Object.keys(state.storage).map((k) => k.replace(/\/$/, ""));
  return [key.replace(/\/$/, ""), ...(recursive ? all.filter((k) => k.startsWith(folderKey)) : [])];
}

const itemKeyOf = (url: URL, prefix: RegExp) => {
  const rest = decodeURIComponent(url.pathname.replace(prefix, ""));
  const [repo = "", ...segs] = rest.split("/");
  return { repo, key: `${repo}/${segs.filter(Boolean).join("/")}` };
};
const STORAGE = /^.*\/artifactory\/api\/storage\//;
const exists = (key: string) => !!state.storage[key] || !!state.storage[`${key}/`] || key.endsWith("/");

/** Storage key of an item: `<repo>/<path>`, the repository root `<repo>/`. */
const storageKey = (repo: string, path: string) => {
  const p = path.replace(/^\/+|\/+$/g, "");
  return p ? `${repo}/${p}` : `${repo}/`;
};
/** Keys of an item and everything under it. */
const subtree = (key: string) =>
  Object.keys(state.storage).filter((k) => k === key || k.startsWith(key.endsWith("/") ? key : `${key}/`));
const parentKey = (key: string) => {
  const at = key.lastIndexOf("/");
  const repo = key.slice(0, key.indexOf("/"));
  return at <= repo.length ? `${repo}/` : key.slice(0, at);
};

function unlink(key: string) {
  const parent = state.storage[parentKey(key)];
  const uri = `/${key.split("/").pop()}`;
  if (parent?.children) parent.children = parent.children.filter((c) => c.uri !== uri);
}

function removeTree(key: string) {
  for (const k of subtree(key)) {
    delete state.storage[k];
    delete state.content[k];
    delete state.properties[k];
  }
  unlink(key);
}

/** Create the folders above `key` (up to the repository root) and link `key` into its parent. */
function link(key: string, folder: boolean) {
  const pk = parentKey(key);
  const [repo, ...segs] = pk.replace(/\/$/, "").split("/");
  if (!state.storage[pk]) {
    state.storage[pk] = { repo, path: `/${segs.join("/")}`, children: [] };
    if (segs.length) link(pk, true);
  }
  const parent = state.storage[pk];
  const uri = `/${key.split("/").pop()}`;
  parent.children ??= [];
  if (!parent.children.some((c) => c.uri === uri)) parent.children.push({ uri, folder });
}

function copyTree(src: string, dst: string) {
  const [dstRepo] = dst.split("/");
  for (const k of subtree(src)) {
    const nk = dst + k.slice(src.length);
    const item = structuredClone(state.storage[k]);
    state.storage[nk] = { ...item, repo: dstRepo, path: `/${nk.slice(dstRepo.length + 1)}` };
    if (state.content[k] !== undefined) state.content[nk] = structuredClone(state.content[k]);
    if (state.properties[k]) state.properties[nk] = structuredClone(state.properties[k]);
  }
  link(dst, state.storage[src]?.children !== undefined);
}

const hex = async (alg: "SHA-1" | "SHA-256", data: Uint8Array) =>
  [...new Uint8Array(await crypto.subtle.digest(alg, data as BufferSource))].map((b) => b.toString(16).padStart(2, "0")).join("");

/** Store a deployed file (and its folders) and answer the item-created body. */
function storeFile(
  repo: string,
  path: string,
  size: number,
  checksums: { sha1?: string; sha256?: string; md5?: string },
  props: Record<string, string[]>,
  originalChecksums?: { sha1?: string; sha256?: string },
) {
  const key = `${repo}/${path}`;
  const item = {
    repo,
    path: `/${path}`,
    size: String(size),
    created: new Date().toISOString(),
    createdBy: "admin",
    downloadUri: `http://localhost/artifactory/${key}`,
    checksums,
    originalChecksums,
  };
  state.storage[key] = item;
  link(key, false);
  if (Object.keys(props).length > 0) state.properties[key] = { ...state.properties[key], ...props };
  return item;
}

/** Entries of a zip archive from its local file headers (enough for the stored zips the tests build). */
function zipEntries(data: Uint8Array): { name: string; size: number }[] | undefined {
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const out: { name: string; size: number }[] = [];
  let at = 0;
  while (at + 30 <= data.length && view.getUint32(at, true) === 0x04034b50) {
    const size = view.getUint32(at + 18, true);
    const nameLen = view.getUint16(at + 26, true);
    const extraLen = view.getUint16(at + 28, true);
    const name = new TextDecoder().decode(data.subarray(at + 30, at + 30 + nameLen));
    if (!name.endsWith("/")) out.push({ name, size: view.getUint32(at + 22, true) });
    at += 30 + nameLen + extraLen + size;
  }
  return out.length > 0 ? out : undefined;
}

const messages = (level: "INFO" | "ERROR", message: string, status = 200) =>
  HttpResponse.json({ messages: [{ level, message }] }, { status });

/** `POST /artifactory/api/copy|move/{repo}/{path}?to=/{repo}/{path}&dry=1` (REQ-CLI-026..029). */
function transfer(op: "copy" | "move") {
  return ({ request }: { request: Request }) => {
    const url = new URL(request.url);
    const { repo, key } = itemKeyOf(url, new RegExp(`^.*/artifactory/api/${op}/`));
    const src = storageKey(repo, key.slice(repo.length + 1));
    const to = decodeURIComponent(url.searchParams.get("to") ?? "").replace(/^\/+/, "");
    const [toRepo = "", ...toSegs] = to.split("/");
    const dst = storageKey(toRepo, toSegs.join("/"));
    if (!state.storage[src] || src.endsWith("/")) return messages("ERROR", `Could not find item ${src}`, 400);
    const target = state.repos.find((r) => r.key === toRepo);
    if (!target || (target.rclass !== "local" && target.rclass !== "federated"))
      return messages("ERROR", `Target repository ${toRepo} does not exist or is not a local repository`, 400);
    if (dst === src || dst.startsWith(`${src}/`)) return messages("ERROR", "The target cannot be the source or inside it", 400);
    const verb = op === "copy" ? "Copying" : "Moving";
    if (url.searchParams.get("dry") === "1") return messages("INFO", `Dry run for ${verb.toLowerCase()} ${src} to ${dst} completed successfully`);
    copyTree(src, dst);
    if (op === "move") removeTree(src);
    return messages("INFO", `${verb} ${src} to ${dst} completed successfully`);
  };
}

const TRASH = "auto-trashcan";
const TRASH_PROPS = ["trash.time", "trash.deletedBy", "trash.originalRepository", "trash.originalPath"];

/** Delete from a local or federated repository: the item and everything under it go to the trash can first. */
function toTrash(repo: string, key: string) {
  const dst = `${TRASH}/${key}`;
  removeTree(dst);
  copyTree(key, dst);
  state.properties[dst] = {
    ...state.properties[dst],
    "trash.time": [String(Date.now())],
    "trash.deletedBy": [state.isAdmin ? "admin" : "dev"],
    "trash.originalRepository": [repo],
    "trash.originalPath": [key.slice(repo.length + 1)],
  };
}

/** `<repo>/<path>` inside the trash can from a `/api/trash/<op>/<path>` URL. */
const trashKey = (url: URL, op: string) =>
  storageKey(TRASH, decodeURIComponent(url.pathname.replace(new RegExp(`^.*/artifactory/api/trash/${op}/?`), "")));

const trashHandlers = [
  // backend pending: GET /artifactory/api/storage/auto-trashcan/{path} (404 while the trash can is off)
  http.get("*/artifactory/api/storage/auto-trashcan*", () => (state.trashEnabled ? undefined : err(404, "Unable to find item"))),
  // backend pending: POST /artifactory/api/trash/restore/{path}?to={repo}/{path}
  http.post("*/artifactory/api/trash/restore/*", ({ request }) => {
    const url = new URL(request.url);
    const src = trashKey(url, "restore");
    if (src.endsWith("/") || !state.storage[src]) return err(404, `Could not find ${src} in the trash can`);
    const props = state.properties[src] ?? {};
    const rel = src.slice(TRASH.length + 1);
    const to =
      url.searchParams.get("to")?.replace(/^\/+|\/+$/g, "") ||
      (props["trash.originalRepository"] ? `${props["trash.originalRepository"][0]}/${props["trash.originalPath"]?.[0] ?? ""}` : rel);
    const [toRepo = "", ...toSegs] = to.split("/");
    const target = state.repos.find((r) => r.key === toRepo);
    if (!target || (target.rclass !== "local" && target.rclass !== "federated"))
      return err(400, `Target repository ${toRepo} does not exist or is not a local repository`);
    const dst = storageKey(toRepo, toSegs.join("/"));
    if (dst.endsWith("/")) return err(400, "Restore needs a target path inside the repository");
    copyTree(src, dst);
    for (const k of subtree(dst)) {
      const p = state.properties[k];
      if (p) for (const name of TRASH_PROPS) delete p[name];
    }
    removeTree(src);
    return new HttpResponse(`Successfully restored ${rel} to ${dst}`, { status: 200 });
  }),
  // backend pending: DELETE /artifactory/api/trash/clean/{path}
  http.delete("*/artifactory/api/trash/clean/*", ({ request }) => {
    const key = trashKey(new URL(request.url), "clean");
    if (key.endsWith("/") || !state.storage[key]) return err(404, `Could not find ${key} in the trash can`);
    removeTree(key);
    return new HttpResponse(null, { status: 204 });
  }),
  // backend pending: POST /artifactory/api/trash/empty (admins)
  http.post("*/artifactory/api/trash/empty", () => {
    if (!state.isAdmin) return err(403, "Only an administrator can empty the trash can");
    for (const c of state.storage[`${TRASH}/`]?.children ?? []) removeTree(`${TRASH}${c.uri}`);
    return new HttpResponse(null, { status: 204 });
  }),
];

const tokenResponse = () =>
  HttpResponse.json({
    access_token: "mock-access",
    refresh_token: "mock-refresh",
    expires_in: 1800,
    token_type: "Bearer",
    must_change_password: false,
  });

/** This site's member URL of a federated repository. */
const ownMemberUrl = (key: string) => `${state.urlBase || "http://localhost:3000"}/artifactory/${key}`;
const isOwnMember = (url: string) => url.toLowerCase().startsWith(`${(state.urlBase || "http://localhost:3000").toLowerCase()}/`);

/** The federated repository `key` (admins), or the error message. */
function federatedRepo(key: string): RepositoryConfig | string {
  if (!state.isAdmin) return "Forbidden: admin only";
  const repo = state.repos.find((r) => r.key === key);
  if (!repo) return `Repository ${key} does not exist`;
  if (repo.rclass !== "federated") return `${key} is not a federated repository`;
  return repo;
}

const fedError = (message: string) =>
  err(message.startsWith("Forbidden") ? 403 : message.startsWith("Repository") ? 404 : 400, message);

/** Monitored federated repositories (admins), optionally of one project. */
const monitoredRepos = (project: string | null) => state.fedMonitor.filter((r) => !project || r.projectKey === project);

/** The monitored federated repository `key` (admins), or the error message. */
function monitoredRepo(key: string): (typeof state.fedMonitor)[number] | string {
  if (!state.isAdmin) return "Forbidden: admin only";
  return state.fedMonitor.find((r) => r.repoKey === key) ?? `Repository ${key} does not exist`;
}

/** Federated members: absolute `<site>/artifactory/<key>` URLs, each once. */
/** A local or remote repository whose replications are read or changed, or the reason it cannot be. */
function replicatedRepo(key: string): RepositoryConfig | "forbidden" | "missing" | "unsupported" {
  if (!state.isAdmin) return "forbidden";
  const r = state.repos.find((x) => x.key === key);
  if (!r) return "missing";
  return r.rclass === "local" || r.rclass === "remote" ? r : "unsupported";
}
const replError = (why: "forbidden" | "missing" | "unsupported") =>
  why === "forbidden"
    ? err(403, "Forbidden")
    : why === "missing"
      ? err(400, "Repository does not exist")
      : err(400, "Replication is only supported for local and remote repositories");
/** Never send a stored password back. */
const publicReplication = ({ password: _p, ...rest }: ReplicationConfig) => (void _p, rest);
function replicationProblem(r: ReplicationConfig, rclass: string): string | undefined {
  if (!r.cronExp?.trim()) return "cronExp is required";
  if (r.cronExp.trim().split(/\s+/).length < 6) return `Invalid cron expression: ${r.cronExp}`;
  if (rclass === "local") {
    if (!r.url || !/^https?:\/\//.test(r.url)) return "A push replication needs the URL of its target repository";
    if (r.url.includes("unreachable")) return `Could not connect to ${r.url}`;
  }
  return undefined;
}

function federationMembersError(members: unknown): string | undefined {
  if (members === undefined) return undefined;
  if (!Array.isArray(members)) return "members must be a list";
  const seen = new Set<string>();
  for (const m of members as { url?: unknown }[]) {
    const url = typeof m?.url === "string" ? m.url : "";
    if (!/^https?:\/\/[^/]+(\/.*)?\/artifactory\/[^/]+$/.test(url)) return `Invalid member URL: ${url}`;
    if (seen.has(url.toLowerCase())) return `Duplicate member: ${url}`;
    seen.add(url.toLowerCase());
  }
  return undefined;
}

/** REQ-REPOS-010 and open question 5: members exist, match the package type (any for generic) and close no cycle. */
function virtualMembersError(key: string, packageType: string, members: unknown): string | undefined {
  if (members === undefined) return undefined;
  if (!Array.isArray(members)) return "repositories must be a list of keys";
  for (const m of members as string[]) {
    const r = state.repos.find((x) => x.key === m);
    if (!r) return `Repository ${m} does not exist`;
    if (packageType.toLowerCase() !== "generic" && r.packageType.toLowerCase() !== packageType.toLowerCase())
      return `Repository ${m} has package type ${r.packageType}, not ${packageType}`;
  }
  const reaches = (k: string, seen: Set<string>): boolean => {
    if (k === key) return true;
    if (seen.has(k)) return false;
    seen.add(k);
    return (state.repos.find((x) => x.key === k)?.repositories ?? []).some((m) => reaches(m, seen));
  };
  if ((members as string[]).some((m) => reaches(m, new Set()))) return `Repository ${key} would include itself`;
  return undefined;
}

/** A record as the list calls return it: without predicate, specification and the mock-only fields. */
const evidenceSummary = ({ predicate: _p, spec: _s, signature: _g, entity: _e, package: _k, ...rest }: MockEvidence) => (void [_p, _s, _g, _e, _k], rest);
const evidenceBroken = (call: string) => (state.brokenEvidence.includes(call) ? err(500, `Evidence ${call} failed`) : undefined);
const evidenceHandlers = [
  // backend pending: every /evidence/api/v1 call and POST /onemodel/api/v1/graphql (task 8.7)
  http.get("*/evidence/api/v1/subject/*", ({ request }) => {
    const path = decodeURIComponent(new URL(request.url).pathname.replace(/^.*\/evidence\/api\/v1\/subject\//, ""));
    state.evidenceCalls.push(`subject:${path}`);
    return evidenceBroken("subject") ?? HttpResponse.json({ evidence: state.evidence.filter((e) => e.subject?.repo_path === path).map(evidenceSummary) });
  }),
  http.get("*/evidence/api/v1/evidence-search", ({ request }) => {
    const q = new URL(request.url).searchParams;
    state.evidenceCalls.push(`search:${q.toString()}`);
    const broken = evidenceBroken("search");
    if (broken) return broken;
    const want = (k: string, v: string | undefined) => !q.get(k) || q.get(k) === v;
    const found = state.evidence.filter(
      (e) =>
        e.package &&
        want("package_type", e.package.type) &&
        want("package_name", e.package.name) &&
        want("package_version", e.package.version) &&
        want("repository_key", e.package.repo),
    );
    return HttpResponse.json({ evidence: found.map(evidenceSummary) });
  }),
  http.get("*/evidence/api/v1/evidence-by-id/:id", ({ params }) => {
    const broken = evidenceBroken("id");
    if (broken) return broken;
    const e = state.evidence.find((x) => x.id === params.id);
    if (!e) return err(404, `Evidence ${String(params.id)} not found`);
    const { entity: _e, package: _k, ...detail } = e;
    void [_e, _k];
    return HttpResponse.json(detail);
  }),
  http.get("*/evidence/api/v1/entity/:type/:id", ({ params, request }) => {
    const project = new URL(request.url).searchParams.get("project");
    state.evidenceCalls.push(`entity:${String(params.type)}:${String(params.id)}${project ? `:${project}` : ""}`);
    return (
      evidenceBroken("entity") ??
      HttpResponse.json({ evidence: state.evidence.filter((e) => e.entity?.type === params.type && e.entity?.id === params.id).map(evidenceSummary) })
    );
  }),
  http.delete("*/evidence/api/v1/evidence/:id", ({ params }) => {
    if (!state.isAdmin) return err(403, "Only an administrator can delete evidence");
    const broken = evidenceBroken("delete");
    if (broken) return broken;
    const before = state.evidence.length;
    state.evidence = state.evidence.filter((e) => e.id !== params.id);
    if (state.evidence.length === before) return err(404, `Evidence ${String(params.id)} not found`);
    state.evidenceCalls.push(`delete:${String(params.id)}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.post("*/onemodel/api/v1/graphql", async ({ request }) => {
    const body = (await request.json()) as { query?: string; variables?: { name?: string; version?: string } };
    const key = versionKey(body.variables?.name ?? "", body.variables?.version ?? "");
    state.evidenceCalls.push(`graphql:${key}`);
    if (state.brokenEvidence.includes("graphql")) return HttpResponse.json({ data: null, errors: [{ message: "Evidence graph unavailable" }] });
    const files = state.bundleDetails[key]?.artifacts ?? mockReceivedArtifacts[key] ?? [];
    const edges = files.map((a) => ({
      node: {
        path: a.path,
        evidenceConnection: {
          edges: state.evidence
            .filter((e) => e.subject?.repo_path === a.path)
            .map((e) => ({
              node: {
                id: e.id,
                name: e.name,
                predicateType: e.predicate_type,
                predicateSlug: e.predicate_slug,
                createdAt: e.created_at,
                createdBy: e.created_by,
                verified: e.verified,
                downloadPath: e.download_path,
              },
            })),
        },
      },
    }));
    return HttpResponse.json({ data: { releaseBundleVersion: { getVersion: { artifactsConnection: { edges } } } } });
  }),
];

/** Mirror the backend's script-readable `ak_session` hint cookie (session/session.ts). */
export function sessionHint(on: boolean) {
  if (typeof document !== "undefined") document.cookie = on ? "ak_session=1; Path=/" : "ak_session=; Path=/; Max-Age=0";
}

export const handlers = [
  ...workspaceHandlers,
  ...operationHandlers,
  ...trashHandlers,
  // --- native auth (/api/v1/auth) ---
  http.post("*/api/v1/auth/login", async ({ request }) => {
    const body = (await request.json()) as { username?: string; password?: string };
    if (body.username === "admin" && body.password === state.password) {
      state.signedIn = true;
      state.refreshable = true;
      sessionHint(true);
      return tokenResponse();
    }
    return HttpResponse.json({ code: "UNAUTHORIZED", message: "Invalid credentials" }, { status: 401 });
  }),
  http.post("*/api/v1/auth/sso/gate", () => {
    if (!state.gate) return HttpResponse.json({ code: "NOT_FOUND", message: "Gate sign-in is not enabled" }, { status: 404 });
    state.signedIn = true;
    state.refreshable = true;
    sessionHint(true);
    return tokenResponse();
  }),
  http.post("*/api/v1/auth/refresh", () => {
    if (!state.refreshable) return HttpResponse.json({ message: "Invalid or expired refresh token" }, { status: 401 });
    state.signedIn = true;
    sessionHint(true);
    return tokenResponse();
  }),
  http.post("*/api/v1/auth/logout", () => {
    state.signedIn = false;
    state.refreshable = false;
    sessionHint(false);
    return HttpResponse.json({});
  }),
  http.get("*/api/v1/auth/me", () =>
    state.signedIn
      ? HttpResponse.json(state.isAdmin ? mockUser : { ...mockUser, username: "dev", email: "dev@arsenal.local", display_name: "Dev User", is_admin: false })
      : HttpResponse.json({ message: "Unauthorized" }, { status: 401 }),
  ),

  // --- /artifactory/api ---
  http.get("*/artifactory/api/system/ping", () => HttpResponse.text("OK")),
  http.get("*/artifactory/api/system/version", () =>
    HttpResponse.json({ version: "0.0.0-mock", revision: "mock", addons: [], instanceName: "arsenal-mock" }),
  ),
  // backend pending: GET /artifactory/api/system/configuration
  http.get("*/artifactory/api/system/configuration", () =>
    state.isAdmin ? new HttpResponse(descriptorXml(), { headers: { "Content-Type": "application/xml" } }) : err(403, "Forbidden"),
  ),
  // backend pending: PATCH /artifactory/api/system/configuration (YAML merge patch; JSON is valid YAML)
  http.patch("*/artifactory/api/system/configuration", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    let patch: unknown;
    try {
      patch = JSON.parse(await request.text());
    } catch {
      return err(400, "The configuration patch is not valid YAML");
    }
    if (!isObj(patch)) return err(400, "The configuration patch is empty");
    state.configPatches.push(patch);
    const problem = applyConfigPatch(patch);
    return problem ? err(409, problem) : HttpResponse.text("Artifactory configuration patched successfully");
  }),
  // POST /api/v1/admin/smtp/test (served by the backend): `{to}` → `{success, message}`
  http.post("*/api/v1/admin/smtp/test", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Admin privileges required");
    const body = (await request.json()) as { to?: string };
    const to = (body.to ?? "").trim();
    state.smtpTests.push(to);
    if (!state.mail.enabled || !state.mail.host) return HttpResponse.json({ error: "VALIDATION_ERROR", message: "SMTP is not configured. Set SMTP_HOST to enable email delivery." }, { status: 400 });
    if (!/^[^\s@]+@[^\s@]+$/.test(to)) return HttpResponse.json({ error: "VALIDATION_ERROR", message: `Invalid recipient address '${to}'` }, { status: 400 });
    if (state.smtpRefusal) return HttpResponse.json({ error: "BAD_GATEWAY", message: `SMTP test failed: ${state.smtpRefusal}` }, { status: 502 });
    return HttpResponse.json({ success: true, message: `Test email sent to ${to}` });
  }),
  // backend pending: PUT /artifactory/api/system/configuration/baseUrl (plain-text URL, empty clears it)
  http.put("*/artifactory/api/system/configuration/baseUrl", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const url = (await request.text()).trim();
    state.baseUrlCalls.push(url);
    if (url && !/^https?:\/\/[^/\s]+/.test(url)) return err(400, `'${url}' is not a valid URL`);
    state.urlBase = url;
    return HttpResponse.text(`URL base has been updated successfully to "${url}"`);
  }),
  // backend pending: POST /artifactory/api/maven
  http.post("*/artifactory/api/maven", ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const repos = new URL(request.url).searchParams.get("repos") ?? "";
    state.indexerRuns.push(repos);
    return HttpResponse.text(`Maven indexing scheduled for ${repos || "all included repositories"}`);
  }),
  // backend pending: POST /artifactory/api/artifactactions/restore_layout
  http.post("*/artifactory/api/artifactactions/restore_layout", ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const url = new URL(request.url);
    const key = url.searchParams.get("repoKey") ?? "";
    const repo = state.repos.find((r) => r.key === key);
    if (!repo) return err(404, `Repository '${key}' not found`);
    if (url.searchParams.get("packageType") !== "HuggingFaceML") return err(400, "Only HuggingFaceML repositories can be restored");
    if (state.restoredLayouts.includes(key)) return err(409, `No layout snapshot left for '${key}'`);
    state.restoredLayouts.push(key);
    return HttpResponse.text(`The layout of '${key}' was restored from its snapshot`);
  }),
  // backend pending: POST /artifactory/api/artifactexport/repository
  http.post("*/artifactory/api/artifactexport/repository", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const body = (await request.json()) as Partial<RepositoryExportRequest>;
    const repo = state.repos.find((r) => r.key === body.repository);
    if (!repo) return err(404, `Repository '${body.repository ?? ""}' not found`);
    if (repo.rclass !== "local" && repo.rclass !== "federated") return err(400, `Only local and federated repositories can be exported, '${repo.key}' is ${repo.rclass}`);
    const path = (body.exportPath ?? "").replace(/\/+$/, "");
    if (!path.startsWith("/")) return err(400, "The export path must be an absolute folder on the server");
    if (path.startsWith("/readonly")) return err(500, `Cannot write to '${path}': permission denied`);
    const flags = [body.includeMetadata ? "metadata" : "", body.m2 ? "m2" : "", body.verbose ? "verbose" : ""].filter(Boolean).join(",");
    state.transferCalls.push(`export:${repo.key}:${path}${flags ? `:${flags}` : ""}`);
    state.tasks.push({ id: `task-export-${state.transferCalls.length}`, type: "RepositoryExportJob", state: "finished", description: `Export of ${repo.key} to ${path}/${repo.key}` });
    const lines = [`Exporting repository '${repo.key}' to '${path}/${repo.key}'.`];
    if (body.verbose) lines.push(`Exported ${repo.key}/.index`, `Exported ${repo.key}/README.md`);
    lines.push(`Repository '${repo.key}' exported.`);
    return HttpResponse.text(lines.join("\n"));
  }),
  // backend pending: POST /artifactory/api/import/repositories
  http.post("*/artifactory/api/import/repositories", ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const q = new URL(request.url).searchParams;
    const path = (q.get("path") ?? "").replace(/\/+$/, "");
    const key = q.get("repo") ?? "";
    if (!path.startsWith("/")) return err(400, "The import path must be an absolute folder on the server");
    if (path.startsWith("/missing")) return err(404, `Folder '${path}' does not exist on the server`);
    const repo = key ? state.repos.find((r) => r.key === key) : undefined;
    if (key && !repo) return err(404, `Repository '${key}' not found`);
    if (repo && repo.rclass !== "local" && repo.rclass !== "federated") return err(400, `Cannot import into ${repo.rclass} repository '${key}'`);
    state.transferCalls.push(`import:${key || "*"}:${path}:metadata=${q.get("metadata")}:verbose=${q.get("verbose")}`);
    state.tasks.push({ id: `task-import-${state.transferCalls.length + 1}`, type: "RepositoryImportJob", state: "finished", description: `Import of ${path} into ${key || "all repositories"}` });
    const targets = key ? [key] : state.repos.filter((r) => r.rclass === "local").map((r) => r.key);
    const lines = [`Importing '${path}' into ${key ? `'${key}'` : "all repositories"}.`];
    if (q.get("verbose") === "1") lines.push(...targets.map((k) => `Imported ${key ? path : `${path}/${k}`} into ${k}`));
    lines.push(`Import finished: ${targets.length} repositor${targets.length === 1 ? "y" : "ies"}.`);
    return HttpResponse.text(lines.join("\n"));
  }),
  // backend pending: GET /artifactory/api/tasks
  http.get("*/artifactory/api/tasks", () => {
    if (!state.isAdmin) return err(403, "Forbidden");
    return HttpResponse.json({ tasks: state.tasks });
  }),
  // backend pending: GET /artifactory/api/npm/auth
  http.get("*/artifactory/api/npm/auth", () =>
    HttpResponse.text(`_auth = ${btoa(`${state.isAdmin ? "admin" : "dev"}:mock-secret`)}\n`),
  ),
  // GET /artifactory/api/v1/storage/tree: the server's cached storage rollup.
  // `repo` + `path` answer one folder (its children paged by `offset`/`limit`).
  http.get("*/artifactory/api/v1/storage/tree", ({ request }) => {
    const q = new URL(request.url).searchParams;
    const head = {
      computedAt: "2026-12-19T10:15:00Z",
      ageSeconds: 30,
      refreshing: false,
      elapsedMs: q.get("refresh") ? 2400 : 1200,
      rows: 56,
    };
    const repo = q.get("repo");
    const path = q.get("path");
    if (repo && path !== null) {
      let node: StorageTreeNode | undefined = state.repos.some((r) => r.key === repo) ? mockStorageTreeNode(repo) : undefined;
      for (const seg of path.split("/").filter(Boolean)) node = node?.children?.find((c) => c.name === seg);
      if (!node || node.files === 0) return HttpResponse.json({ ...head, node: null });
      const offset = Number(q.get("offset") ?? 0);
      const limit = Number(q.get("limit") ?? 500);
      const children = (node.children ?? []).slice(offset, offset + limit).map(({ children: _c, more: _m, ...c }) => c);
      const more = Math.max(0, (node.children ?? []).length - offset - limit);
      return HttpResponse.json({ ...head, node: { ...node, children, more: more || undefined } });
    }
    const depth = Number(q.get("depth") ?? 3);
    return HttpResponse.json({
      ...head,
      repositories: state.repos.map((r) => {
        const n = mockStorageTreeNode(r.key);
        return depth === 0 ? { ...n, children: undefined, more: undefined } : n;
      }),
    });
  }),
  // backend pending: GET /artifactory/api/storageinfo
  http.get("*/artifactory/api/storageinfo", () =>
    HttpResponse.json({
      ...mockStorageInfo,
      repositoriesSummaryList: [
        ...state.repos.map((r) => ({
          repoKey: r.key,
          repoType: r.rclass.toUpperCase(),
          packageType: r.packageType,
          ...(mockRepoSizes[r.key] ?? { usedSpace: "0 bytes", usedSpaceInBytes: 0, filesCount: 0 }),
        })),
        { repoKey: "TOTAL", repoType: "NA", usedSpace: "4.4 GB", filesCount: 56 },
      ],
    }),
  ),
  http.get("*/artifactory/api/repositories", ({ request }) => {
    const url = new URL(request.url);
    const type = url.searchParams.get("type");
    const pkg = url.searchParams.get("packageType")?.toLowerCase();
    const project = url.searchParams.get("project");
    const list = state.repos
      .filter((r) => !project || r.projectKey === project)
      .filter((r) => !type || r.rclass === type)
      .filter((r) => !pkg || r.packageType.toLowerCase() === pkg)
      .map(toSummary);
    return HttpResponse.json(list);
  }),
  // backend pending: GET /artifactory/api/repositories/configurations
  http.get("*/artifactory/api/repositories/configurations", () => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const out: Record<string, RepositoryConfig[]> = {};
    for (const r of state.repos) (out[r.rclass.toUpperCase()] ??= []).push(r);
    return HttpResponse.json(out);
  }),
  // backend pending: GET /artifactory/api/v3/repositories
  http.get("*/artifactory/api/v3/repositories", ({ request }) => {
    const url = new URL(request.url);
    const limit = Number(url.searchParams.get("limit") ?? 1000);
    const offset = Number(url.searchParams.get("offset") ?? 0);
    const all = state.repos.map((r) => ({
      key: r.key,
      rclass: r.rclass === "federated" ? "local" : r.rclass,
      packageType: r.packageType,
      federated: r.rclass === "federated",
      lastActivity: mockRepoActivity[r.key],
    }));
    return HttpResponse.json(all.slice(offset, offset + limit), { headers: { "X-Total-Count": String(all.length) } });
  }),
  http.get("*/artifactory/api/repositories/:key/registry-policy", ({ params }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    if (!state.repos.some((r) => r.key === params.key)) return err(404, "Repository not found");
    return HttpResponse.json(state.registryPolicies.get(String(params.key)) ?? { immutableTags: [], requireSignature: false, trustedPublicKeys: [] });
  }),
  http.put("*/artifactory/api/repositories/:key/registry-policy", async ({ params, request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    if (!state.repos.some((r) => r.key === params.key)) return err(404, "Repository not found");
    const policy = (await request.json()) as RegistryPolicy;
    state.registryPolicies.set(String(params.key), policy);
    return HttpResponse.json(policy);
  }),
  // backend pending: DELETE /artifactory/api/repositories/{key}
  http.delete("*/artifactory/api/repositories/:key", ({ params }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const i = state.repos.findIndex((r) => r.key === params.key);
    if (i < 0) return err(404, `Repository ${String(params.key)} does not exist`);
    state.repos.splice(i, 1);
    state.registryPolicies.delete(String(params.key));
    return HttpResponse.json({ repoKey: params.key, statusMsg: "Repository deleted", deletedArtifactsCount: 0, success: true });
  }),
  // backend pending: DELETE /artifactory/api/v2/repositories/batch
  http.delete("*/artifactory/api/v2/repositories/batch", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const keys = (await request.json()) as string[];
    if (!Array.isArray(keys) || keys.length === 0) return HttpResponse.json({ statusMessage: "No repositories given" }, { status: 400 });
    const reports = keys.map((key) => {
      const i = state.repos.findIndex((r) => r.key === key);
      if (i < 0) return { repoKey: key, statusMsg: `Repository ${key} does not exist`, success: false };
      state.repos.splice(i, 1);
      state.registryPolicies.delete(key);
      return { repoKey: key, statusMsg: "Repository deleted", deletedArtifactsCount: 0, success: true };
    });
    return HttpResponse.json({ reports }, { status: reports.every((r) => r.success) ? 200 : 207 });
  }),
  // backend pending: GET /artifactory/api/repositories/existence
  http.get("*/artifactory/api/repositories/existence", ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const key = new URL(request.url).searchParams.get("repoKey") ?? "";
    const repo = state.repos.find((r) => r.key === key);
    return HttpResponse.json({ exists: Boolean(repo), matchingRepoTypes: repo ? [repo.rclass.toUpperCase()] : [], projectKey: repo?.projectKey ?? "" });
  }),
  // backend pending: PUT /artifactory/api/repositories/{key} (create)
  http.put("*/artifactory/api/repositories/:key", async ({ params, request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const key = String(params.key);
    const body = (await request.json()) as RepositoryConfig;
    if (body.key && body.key !== key) return err(400, "Repository key in the body does not match the path");
    if (!body.rclass) return err(400, "Missing repository type");
    if (state.repos.some((r) => r.key === key)) return err(400, `Case insensitive repository key already exists: ${key}`);
    if (!/^[A-Za-z0-9._-]{1,64}$/.test(key)) return err(400, `Invalid repository key: ${key}`);
    if (body.rclass === "remote" && !/^https?:\/\/[^/]+/.test(String(body.url ?? ""))) return err(400, "Remote repository needs an absolute http(s) URL");
    if (body.rclass === "virtual") {
      const problem = virtualMembersError(key, body.packageType, body.repositories);
      if (problem) return err(400, problem);
    }
    if (body.rclass === "federated") {
      const problem = federationMembersError(body.members);
      if (problem) return err(400, problem);
    }
    const stored: RepositoryConfig = { ...body, key };
    delete stored.password;
    // A new federated repository always has this site as a member.
    if (stored.rclass === "federated" && !(stored.members ?? []).some((m) => isOwnMember(m.url)))
      stored.members = [{ url: ownMemberUrl(key), enabled: true }, ...(stored.members ?? [])];
    state.repos.push(stored);
    return HttpResponse.text(`Successfully created repository '${key}'`);
  }),
  // backend pending: POST /artifactory/api/repositories/{key} (update)
  http.post("*/artifactory/api/repositories/:key", async ({ params, request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const repo = state.repos.find((r) => r.key === params.key);
    if (!repo) return err(404, `Repository ${String(params.key)} does not exist`);
    const patch = (await request.json()) as Partial<RepositoryConfig>;
    if (patch.key && patch.key !== repo.key) return err(409, "Repository key cannot be changed");
    if ((patch.rclass && patch.rclass !== repo.rclass) || (patch.packageType && patch.packageType !== repo.packageType))
      return err(400, "Repository type and package type cannot be changed");
    if (repo.rclass === "virtual") {
      const problem = virtualMembersError(repo.key, repo.packageType, patch.repositories);
      if (problem) return err(400, problem);
    }
    if (repo.rclass === "federated") {
      const problem = federationMembersError(patch.members);
      if (problem) return err(400, problem);
    }
    const { password: _password, ...rest } = patch;
    void _password;
    Object.assign(repo, rest);
    return HttpResponse.text(`Repository ${repo.key} update successful.`);
  }),
  // --- Federation (task 3.5) ---
  // backend pending: POST /artifactory/api/federation/configSync/{key}, fullSync/{key}, forceFullSync/{key}
  ...(["configSync", "fullSync", "forceFullSync"] as const).map((op) =>
    http.post(`*/artifactory/api/federation/${op}/:key`, ({ params }) => {
      const found = federatedRepo(String(params.key));
      if (typeof found === "string") return fedError(found);
      state.federationCalls.push(`${op}:${found.key}`);
      const others = (found.members ?? []).filter((m) => !isOwnMember(m.url)).length;
      return HttpResponse.text(op === "configSync" ? `Configuration pushed to ${others} members` : `Full sync of ${found.key} started`);
    }),
  ),
  // backend pending: POST /artifactory/api/federation/migrate/{key}
  http.post("*/artifactory/api/federation/migrate/:key", ({ params }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const repo = state.repos.find((r) => r.key === params.key);
    if (!repo) return err(404, `Repository ${String(params.key)} does not exist`);
    if (repo.rclass !== "local") return err(400, `Only local repositories can be converted to federated, ${repo.key} is ${repo.rclass}`);
    repo.rclass = "federated";
    repo.members = [{ url: ownMemberUrl(repo.key), enabled: true }];
    return HttpResponse.text(`Repository ${repo.key} converted to federated`);
  }),
  // backend pending: POST /artifactory/api/federation/convertToLocal
  http.post("*/artifactory/api/federation/convertToLocal", async ({ request }) => {
    const { repoKey } = (await request.json()) as { repoKey?: string };
    const found = federatedRepo(String(repoKey ?? ""));
    if (typeof found === "string") return fedError(found);
    found.rclass = "local";
    delete found.members;
    delete found.federationOwner;
    return HttpResponse.text(`Repository ${found.key} converted to local`);
  }),
  // backend pending: POST /artifactory/api/federation/removeMember
  http.post("*/artifactory/api/federation/removeMember", async ({ request }) => {
    const { repoKey, memberUrl } = (await request.json()) as { repoKey?: string; memberUrl?: string };
    const found = federatedRepo(String(repoKey ?? ""));
    if (typeof found === "string") return fedError(found);
    const url = String(memberUrl ?? "");
    if (isOwnMember(url)) return err(400, "The member on this site cannot be removed; convert the repository to local instead");
    const members = found.members ?? [];
    if (!members.some((m) => m.url === url)) return err(404, `${url} is not a member of ${found.key}`);
    found.members = members.filter((m) => m.url !== url);
    return HttpResponse.text(`Member ${url} removed from ${found.key}`);
  }),
  // backend pending: GET /artifactory/api/v2/federation/status/repo/{key}
  http.get("*/artifactory/api/v2/federation/status/repo/:key", ({ params }) => {
    const found = federatedRepo(String(params.key));
    if (typeof found === "string") return fedError(found);
    const mirrors = (found.members ?? [])
      .filter((m) => !isOwnMember(m.url))
      .map((m, i) => ({
        url: m.url,
        status: m.enabled === false ? "PAUSED" : i % 2 ? "LAGGING" : "HEALTHY",
        lagMs: m.enabled === false ? undefined : (i + 1) * 4000,
        lastEventTime: "2026-11-20T09:30:00Z",
        binaryTasksInProgress: m.enabled === false ? 0 : 2,
        binaryTasksFailed: m.enabled === false ? 0 : 1,
      }));
    return HttpResponse.json({
      repoKey: found.key,
      fullyReplicatedCount: 1250,
      metadataOnlyCount: 3,
      binaryTasksInProgress: mirrors.reduce((n, m) => n + m.binaryTasksInProgress, 0),
      binaryTasksFailed: mirrors.reduce((n, m) => n + m.binaryTasksFailed, 0),
      mirrors,
    });
  }),
  // --- Federation monitoring (task 3.6) ---
  // backend pending: GET /artifactory/api/federation/status/stateSummary, stateList, mirrorsLag, unavailableMirrors,
  // connectionStates/{key}, repo/{key}; GET /artifactory/api/federation/state; PUT prioritization/{key};
  // GET binaries/failures/list, PUT binaries/failures/replay, DELETE binaries/failures/delete; POST reconnect
  http.get("*/artifactory/api/federation/status/stateSummary", ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const rows = monitoredRepos(new URL(request.url).searchParams.get("project"));
    const count = (s: string) => rows.filter((r) => r.status === s).length;
    return HttpResponse.json({ inSync: count("HEALTHY"), lagging: count("LAGGING"), failing: count("FAILING"), paused: count("PAUSED"), total: rows.length });
  }),
  http.get("*/artifactory/api/federation/status/stateList", ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    return HttpResponse.json(
      monitoredRepos(new URL(request.url).searchParams.get("project")).map((r) => ({
        repoKey: r.repoKey,
        packageType: r.packageType,
        status: r.status,
        lagMs: r.lagMs,
        memberCount: r.members.length,
        lastEventTime: r.lastEventTime,
        priority: r.priority,
        projectKey: r.projectKey,
      })),
    );
  }),
  http.get("*/artifactory/api/federation/status/mirrorsLag", () => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const lags = state.fedMonitor.flatMap((r) =>
      r.connections.filter((c) => c.latencyMs !== undefined).map((c) => ({ repoKey: r.repoKey, url: c.target, lagMs: c.latencyMs })),
    );
    return HttpResponse.json(lags.sort((a, b) => b.lagMs - a.lagMs).slice(0, 10));
  }),
  http.get("*/artifactory/api/federation/status/unavailableMirrors", () => {
    if (!state.isAdmin) return err(403, "Forbidden");
    return HttpResponse.json(
      state.fedMonitor.flatMap((r) =>
        r.connections.filter((c) => c.status === "FAILING").map((c) => ({ repoKey: r.repoKey, url: c.target, since: c.lastEventTime, reason: c.error })),
      ),
    );
  }),
  http.get("*/artifactory/api/federation/state", () => (state.isAdmin ? HttpResponse.json(state.fedDeployments) : err(403, "Forbidden"))),
  http.get("*/artifactory/api/federation/status/connectionStates/:key", ({ params }) => {
    const r = monitoredRepo(String(params.key));
    if (typeof r === "string") return fedError(r);
    return HttpResponse.json({ repoKey: r.repoKey, members: r.members, connections: r.connections });
  }),
  http.get("*/artifactory/api/federation/status/repo/:key", ({ params }) => {
    const r = monitoredRepo(String(params.key));
    if (typeof r === "string") return fedError(r);
    return HttpResponse.json({
      repoKey: r.repoKey,
      binaryTasksInProgress: r.binaryTasksInProgress,
      binaryTasksFailed: r.failures.length,
      metadataStatus: r.metadataStatus,
      lastEventTime: r.lastEventTime,
    });
  }),
  http.put("*/artifactory/api/federation/prioritization/:key", async ({ params, request }) => {
    const r = monitoredRepo(String(params.key));
    if (typeof r === "string") return fedError(r);
    const { priority } = (await request.json()) as { priority?: string };
    if (priority !== "STANDARD" && priority !== "HIGH") return err(400, "priority must be STANDARD or HIGH");
    r.priority = priority;
    state.federationCalls.push(`priority:${r.repoKey}:${priority}`);
    return HttpResponse.text(`Priority of ${r.repoKey} set to ${priority}`);
  }),
  http.get("*/artifactory/api/federation/binaries/failures/list", ({ request }) => {
    const r = monitoredRepo(new URL(request.url).searchParams.get("repoKey") ?? "");
    if (typeof r === "string") return fedError(r);
    return HttpResponse.json(r.failures);
  }),
  ...(["replay", "delete"] as const).map((op) =>
    http[op === "replay" ? "put" : "delete"](`*/artifactory/api/federation/binaries/failures/${op}`, async ({ request }) => {
      const { repoKey, ids } = (await request.json()) as { repoKey?: string; ids?: string[] };
      const r = monitoredRepo(String(repoKey ?? ""));
      if (typeof r === "string") return fedError(r);
      const hit = r.failures.filter((f) => !ids || ids.includes(f.id));
      if (ids && hit.length !== ids.length) return err(404, "Some of the failures no longer exist");
      r.failures = r.failures.filter((f) => !hit.includes(f));
      if (op === "replay") r.binaryTasksInProgress += hit.length;
      state.federationCalls.push(`${op}:${r.repoKey}:${hit.map((f) => f.id).join(",")}`);
      return HttpResponse.text(`${hit.length} failed binary tasks ${op === "replay" ? "replayed" : "deleted"}`);
    }),
  ),
  http.post("*/artifactory/api/federation/reconnect", async ({ request }) => {
    const { repoKey, memberUrl } = (await request.json()) as { repoKey?: string; memberUrl?: string };
    const r = monitoredRepo(String(repoKey ?? ""));
    if (typeof r === "string") return fedError(r);
    if (memberUrl && !r.members.some((m) => m.url === memberUrl)) return err(404, `${memberUrl} is not a member of ${r.repoKey}`);
    state.federationCalls.push(`reconnect:${r.repoKey}${memberUrl ? `:${memberUrl}` : ""}`);
    return HttpResponse.text(`Reconnecting ${memberUrl ?? `every member of ${r.repoKey}`}`);
  }),
  // backend pending: GET/PUT/POST/DELETE /artifactory/api/replications/{key}, POST /artifactory/api/replications/multiple/{key},
  // POST /artifactory/api/replication/execute/{key}, GET /artifactory/api/replication/{key},
  // GET /artifactory/api/system/replications, POST /artifactory/api/system/replications/block and /unblock
  http.get("*/artifactory/api/replications", () =>
    HttpResponse.json(
      state.repos.filter((r) => (r.replications ?? []).length > 0).map((r) => ({ repoKey: r.key })),
    ),
  ),
  http.get("*/artifactory/api/replications/:key", ({ params }) => {
    const r = replicatedRepo(String(params.key));
    if (typeof r === "string") return replError(r);
    const list = (r.replications ?? []).map(publicReplication);
    if (list.length === 0) return err(404, `No replication is configured for ${r.key}`);
    return HttpResponse.json(r.rclass === "remote" ? list[0] : list);
  }),
  http.put("*/artifactory/api/replications/:key", async ({ params, request }) => {
    const r = replicatedRepo(String(params.key));
    if (typeof r === "string") return replError(r);
    const body = (await request.json()) as ReplicationConfig;
    const problem = replicationProblem(body, r.rclass);
    if (problem) return err(400, problem);
    const list = r.replications ?? [];
    r.replications = r.rclass === "remote" ? [body] : [...list.filter((x) => x.url !== body.url), body];
    state.replicationCalls.push(`create:${r.key}`);
    return HttpResponse.text("Replication created", { status: 201 });
  }),
  http.post("*/artifactory/api/replications/multiple/:key", async ({ params, request }) => {
    const r = replicatedRepo(String(params.key));
    if (typeof r === "string") return replError(r);
    if (r.rclass !== "local") return err(400, "Multi-push replication is only supported for local repositories");
    const body = (await request.json()) as { cronExp?: string; enableEventReplication?: boolean; replications?: ReplicationConfig[] };
    if (!body.cronExp?.trim()) return err(400, "cronExp is required");
    const next: ReplicationConfig[] = [];
    for (const x of body.replications ?? []) {
      const problem = replicationProblem({ ...x, cronExp: body.cronExp }, "local");
      if (problem) return err(400, problem);
      const before = (r.replications ?? []).find((y) => y.url === x.url);
      next.push({ ...before, ...x, cronExp: body.cronExp, enableEventReplication: Boolean(body.enableEventReplication), password: x.password ?? before?.password });
    }
    r.replications = next;
    state.replicationCalls.push(`multiple:${r.key}`);
    return HttpResponse.text("Replications updated");
  }),
  http.post("*/artifactory/api/replications/:key", async ({ params, request }) => {
    const r = replicatedRepo(String(params.key));
    if (typeof r === "string") return replError(r);
    const body = (await request.json()) as ReplicationConfig;
    const list = r.replications ?? [];
    const i = r.rclass === "remote" ? (list.length ? 0 : -1) : list.findIndex((x) => x.url === body.url);
    if (i < 0) return err(404, `No replication of ${r.key} to ${body.url ?? "its upstream"}`);
    const merged = { ...list[i], ...body, password: body.password ?? list[i].password };
    const problem = replicationProblem(merged, r.rclass);
    if (problem) return err(400, problem);
    r.replications = list.map((x, j) => (j === i ? merged : x));
    state.replicationCalls.push(`update:${r.key}`);
    return HttpResponse.text("Replication updated");
  }),
  http.delete("*/artifactory/api/replications/:key", ({ params, request }) => {
    const r = replicatedRepo(String(params.key));
    if (typeof r === "string") return replError(r);
    const url = new URL(request.url).searchParams.get("url");
    const list = r.replications ?? [];
    const kept = url ? list.filter((x) => x.url !== url) : [];
    if (kept.length === list.length) return err(404, `No replication of ${r.key}${url ? ` to ${url}` : ""}`);
    r.replications = kept;
    state.replicationCalls.push(`delete:${r.key}${url ? `:${url}` : ""}`);
    return HttpResponse.text("Replication removed");
  }),
  http.post("*/artifactory/api/replication/execute/:key", ({ params }) => {
    const r = replicatedRepo(String(params.key));
    if (typeof r === "string") return replError(r);
    if (!(r.replications ?? []).length) return err(404, `No replication is configured for ${r.key}`);
    const push = r.rclass === "local";
    if (push ? state.replicationBlock.blockPushReplications : state.replicationBlock.blockPullReplications)
      return err(409, `${push ? "Push" : "Pull"} replications are blocked on this site`);
    const before = state.replicationStatus[r.key];
    state.replicationStatus[r.key] = {
      ...before,
      status: "inprogress",
      targets: push ? (r.replications ?? []).map((x) => ({ ...before?.targets?.find((t) => t.url === x.url), url: x.url ?? "", status: "inprogress" })) : undefined,
    };
    state.replicationCalls.push(`run:${r.key}`);
    return HttpResponse.text(`Replication of ${r.key} scheduled to run`, { status: 202 });
  }),
  http.get("*/artifactory/api/replication/:key", ({ params }) => {
    const r = replicatedRepo(String(params.key));
    if (typeof r === "string") return replError(r);
    return HttpResponse.json(state.replicationStatus[r.key] ?? { status: "never_run" });
  }),
  http.get("*/artifactory/api/system/replications", () => (state.isAdmin ? HttpResponse.json(state.replicationBlock) : err(403, "Forbidden"))),
  ...(["block", "unblock"] as const).map((op) =>
    http.post(`*/artifactory/api/system/replications/${op}`, ({ request }) => {
      if (!state.isAdmin) return err(403, "Forbidden");
      const q = new URL(request.url).searchParams;
      const push = q.get("push") !== "false";
      const pull = q.get("pull") !== "false";
      if (push) state.replicationBlock.blockPushReplications = op === "block";
      if (pull) state.replicationBlock.blockPullReplications = op === "block";
      state.replicationCalls.push(`${op}:${[push && "push", pull && "pull"].filter(Boolean).join(",")}`);
      return HttpResponse.text(`Replications ${op}ed`);
    }),
  ),
  // backend pending: POST /artifactory/api/system/verifyconnection
  http.post("*/artifactory/api/system/verifyconnection", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const { endpoint } = (await request.json()) as { endpoint?: string };
    if (!endpoint || !/^https?:\/\//.test(endpoint)) return err(400, "Invalid URL");
    if (endpoint.includes("unreachable")) return err(400, `Connection failed: could not reach ${endpoint}`);
    return HttpResponse.text("Successfully connected to endpoint");
  }),
  // backend pending: POST /artifactory/api/{type}/{repoKey}/reindex, /api/deb/reindex/{repoKey}, /api/cran/reindex/{repoKey}
  ...["*/artifactory/api/:type/:key/reindex", "*/artifactory/api/:type/reindex/:key"].map((path) =>
    http.post(path, ({ params }) => {
      if (!state.isAdmin) return err(403, "Forbidden");
      const repo = state.repos.find((r) => r.key === params.key);
      if (!repo) return err(404, `Repository ${String(params.key)} does not exist`);
      state.reindexed.push(repo.key);
      return HttpResponse.text(`Reindexing of repository ${repo.key} started`);
    }),
  ),
  http.get("*/artifactory/api/repositories/:key", ({ params }) => {
    const repo = state.repos.find((r) => r.key === params.key);
    return repo ? HttpResponse.json(repo) : err(400, `Bad Request`);
  }),
  http.get("*/artifactory/api/storage/*", ({ request }) => {
    const rest = decodeURIComponent(new URL(request.url).pathname.replace(/^.*\/artifactory\/api\/storage\//, ""));
    const [repo = "", ...segs] = rest.split("/");
    const key = `${repo}/${segs.filter(Boolean).join("/")}`;
    if (new URL(request.url).searchParams.has("list")) {
      // File list (`?list&deep=0`): the upstream of a remote, else the stored children.
      const isRemote = state.repos.some((r) => r.key === repo && r.rclass === "remote");
      const upstream = mockUpstream[key];
      if (upstream) return HttpResponse.json(upstream);
      const children = state.storage[key]?.children;
      if (isRemote || !children) return err(404, "Unable to find item");
      const base = segs.filter(Boolean).join("/");
      return HttpResponse.json({
        files: children.map((c) => {
          const item = state.storage[`${repo}/${base ? `${base}/` : ""}${c.uri.replace(/^\/+/, "")}`];
          return c.folder || !item
            ? { uri: c.uri, folder: c.folder }
            : { uri: c.uri, folder: false, size: Number(item.size ?? 0), lastModified: item.lastModified };
        }),
      });
    }
    // backend pending: GET /artifactory/api/storage/{repo}/{path}?properties (404 when the item has none)
    if (new URL(request.url).searchParams.has("properties")) {
      const props = state.properties[key.replace(/\/$/, "")];
      if (!exists(key)) return err(404, "Unable to find item");
      if (!props || Object.keys(props).length === 0) return err(404, "No properties could be found.");
      return HttpResponse.json({ uri: request.url, properties: props });
    }
    // backend pending: GET /artifactory/api/storage/{repo}/{path}?stats
    if (new URL(request.url).searchParams.has("stats")) {
      if (!state.storage[key]) return err(404, "Unable to find item");
      return HttpResponse.json({ uri: request.url, downloadCount: 0, ...mockStats[key] });
    }
    const item = state.storage[key];
    if (item && state.sha256[key]) return HttpResponse.json({ ...item, checksums: { ...item.checksums, sha256: state.sha256[key] } });
    if (item) return HttpResponse.json(item);
    return segs.filter(Boolean).length === 0 ? HttpResponse.json({ repo, path: "/", children: [] }) : err(404, "Unable to find item");
  }),
  // backend pending: PUT /artifactory/api/storage/{repo}/{path}?properties=k=v&recursive=1
  http.put("*/artifactory/api/storage/*", ({ request }) => {
    const url = new URL(request.url);
    const { key } = itemKeyOf(url, STORAGE);
    const param = url.searchParams.get("properties");
    if (!param) return err(400, "The properties parameter is required");
    if (!exists(key)) return err(404, "Unable to find item");
    const props = parsePropertiesParam(param);
    for (const k of itemKeys(key, url.searchParams.get("recursive") === "1")) {
      state.properties[k] = { ...state.properties[k], ...props };
    }
    return new HttpResponse(null, { status: 204 });
  }),
  // backend pending: DELETE /artifactory/api/storage/{repo}/{path}?properties=k&recursive=1
  http.delete("*/artifactory/api/storage/*", ({ request }) => {
    const url = new URL(request.url);
    const { key } = itemKeyOf(url, STORAGE);
    const param = url.searchParams.get("properties");
    if (!param) return err(400, "The properties parameter is required");
    if (!exists(key)) return err(404, "Unable to find item");
    const names = splitTop(param, ",").map((x) => unescapeProp(x));
    for (const k of itemKeys(key, url.searchParams.get("recursive") === "1")) {
      const next = { ...state.properties[k] };
      for (const n of names) delete next[n];
      state.properties[k] = next;
    }
    return new HttpResponse(null, { status: 204 });
  }),
  // backend pending: PATCH /artifactory/api/metadata/{repo}/{path}
  http.patch("*/artifactory/api/metadata/*", async ({ request }) => {
    const url = new URL(request.url);
    const { key } = itemKeyOf(url, /^.*\/artifactory\/api\/metadata\//);
    if (!exists(key)) return err(404, "Unable to find item");
    const body = (await request.json()) as { props?: Record<string, string | null> };
    if (!body?.props) return err(400, "The props field is required");
    for (const k of itemKeys(key, url.searchParams.get("recursiveProperties") === "1")) {
      const next = { ...state.properties[k] };
      for (const [n, v] of Object.entries(body.props)) {
        if (v === null) delete next[n];
        else next[n] = v.split(",").filter(Boolean);
      }
      state.properties[k] = next;
    }
    return new HttpResponse(null, { status: 204 });
  }),
  // backend pending: POST /artifactory/api/copy/{repo}/{path}, POST /artifactory/api/move/{repo}/{path}
  http.post("*/artifactory/api/copy/*", transfer("copy")),
  http.post("*/artifactory/api/move/*", transfer("move")),
  // backend pending: GET /artifactory/api/archive/download/{repo}/{path}?archiveType=zip
  http.get("*/artifactory/api/archive/download/*", ({ request }) => {
    const url = new URL(request.url);
    const { repo, key } = itemKeyOf(url, /^.*\/artifactory\/api\/archive\/download\//);
    const folder = state.storage[storageKey(repo, key.slice(repo.length + 1))];
    if (!folder?.children) return err(404, "Unable to find folder");
    return new HttpResponse(new Uint8Array([0x50, 0x4b, 0x05, 0x06]), { headers: { "Content-Type": "application/zip" } });
  }),
  // backend pending: DELETE /artifactory/api/docker/{repo}/v2/delete (admins)
  http.delete("*/artifactory/api/docker/:repo/v2/delete", async ({ request, params }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const body = (await request.json()) as { dockerRepository?: string; tag?: string };
    if (!body?.dockerRepository || !body.tag) return err(400, "dockerRepository and tag are required");
    const key = `${params.repo}/${body.dockerRepository}/${body.tag}`;
    if (!state.storage[key]) return err(404, "Tag not found");
    removeTree(key);
    return HttpResponse.text("OK");
  }),
  // backend pending: GET /artifactory/api/search/artifact
  http.get("*/artifactory/api/search/artifact", ({ request }) => {
    const url = new URL(request.url);
    const name = url.searchParams.get("name") ?? "";
    if (!name.trim()) return err(400, "The name parameter is required");
    const repos = url.searchParams.get("repos")?.split(",").filter(Boolean);
    const full = wildcardRegExp(name, true);
    const results = mockFiles
      .filter((f) => !repos || repos.includes(f.split("/")[0]))
      .filter((f) => full.test(f.split("/").pop() ?? ""))
      .map((f) => ({ uri: `${url.origin}/artifactory/api/storage/${f}` }));
    if (!/\binfo\b/.test(request.headers.get("X-Result-Detail") ?? "")) return HttpResponse.json({ results });
    return HttpResponse.json({ results: results.map(({ uri }, i) => ({ uri, ...mockFileInfo(url.origin, uri, i) })) });
  }),
  // backend pending: GET /artifactory/api/search/prop (every key must have one of its comma-separated values)
  http.get("*/artifactory/api/search/prop", ({ request }) => {
    const url = new URL(request.url);
    const wanted = [...url.searchParams.entries()].filter(([k]) => k !== "repos");
    if (wanted.length === 0) return err(400, "At least one property is required");
    const keys = searchableItems().filter((k) => {
      const props = state.properties[k];
      return !!props && wanted.every(([key, values]) => values.split(",").some((v) => props[key]?.some((p) => wildcardRegExp(v, true).test(p))));
    });
    return advancedResults(url, keys);
  }),
  // backend pending: GET /artifactory/api/search/checksum
  http.get("*/artifactory/api/search/checksum", ({ request }) => {
    const url = new URL(request.url);
    const algo = (["md5", "sha1", "sha256"] as const).find((a) => url.searchParams.get(a));
    if (!algo) return err(400, "One of md5, sha1 or sha256 is required");
    const sum = url.searchParams.get(algo)!.toLowerCase();
    const keys = searchableFiles().filter((k) => (state.storage[k]?.checksums?.[algo] ?? (algo === "sha256" ? state.sha256[k] : undefined)) === sum);
    return advancedResults(url, keys);
  }),
  // backend pending: GET /artifactory/api/search/badChecksum
  http.get("*/artifactory/api/search/badChecksum", ({ request }) => {
    const url = new URL(request.url);
    const type = url.searchParams.get("type");
    if (type !== "md5" && type !== "sha1") return err(400, "type must be md5 or sha1");
    const differs = (k: string) => {
      const item = state.storage[k];
      const sent = item?.originalChecksums?.[type];
      return !!sent && sent !== item?.checksums?.[type];
    };
    const label = type === "md5" ? "Md5" : "Sha1";
    return advancedResults(url, searchableFiles().filter(differs), (k) => ({
      [`server${label}`]: state.storage[k]?.checksums?.[type],
      [`client${label}`]: state.storage[k]?.originalChecksums?.[type],
    }));
  }),
  // backend pending: GET /artifactory/api/search/gavc
  http.get("*/artifactory/api/search/gavc", ({ request }) => {
    const url = new URL(request.url);
    const q = Object.fromEntries((["g", "a", "v", "c"] as const).map((k) => [k, url.searchParams.get(k)]));
    if (!q.g && !q.a) return err(400, "Group or artifact is required");
    const keys = searchableFiles().filter((k) => {
      const c = gavcOf(k);
      return !!c && (["g", "a", "v", "c"] as const).every((f) => !q[f] || wildcardRegExp(q[f]!, true).test(c[f]));
    });
    return advancedResults(url, keys);
  }),
  // backend pending: GET /artifactory/api/search/creation
  http.get("*/artifactory/api/search/creation", ({ request }) => {
    const url = new URL(request.url);
    const { from, to } = rangeOf(url);
    return advancedResults(url, searchableFiles().filter((k) => inRange(state.storage[k]?.created, from, to)));
  }),
  // backend pending: GET /artifactory/api/search/dates
  http.get("*/artifactory/api/search/dates", ({ request }) => {
    const url = new URL(request.url);
    const { from, to } = rangeOf(url);
    const fields = (url.searchParams.get("dateFields") ?? "lastModified").split(",");
    const dateOf = (k: string, f: string) => (f === "lastDownloaded" ? lastDownloaded(k) : f === "created" ? state.storage[k]?.created : state.storage[k]?.lastModified);
    const keys = searchableFiles().filter((k) => fields.some((f) => inRange(dateOf(k, f), from, to)));
    return advancedResults(url, keys, (k) => ({ lastDownloaded: lastDownloaded(k) }));
  }),
  // backend pending: GET /artifactory/api/search/usage (never downloaded counts as not used)
  http.get("*/artifactory/api/search/usage", ({ request }) => {
    const url = new URL(request.url);
    const since = Number(url.searchParams.get("notUsedSince"));
    if (!Number.isFinite(since) || since <= 0) return err(400, "notUsedSince is required");
    const keys = searchableFiles().filter((k) => {
      const at = mockStats[k]?.lastDownloaded;
      return !at || at < since;
    });
    return advancedResults(url, keys, (k) => ({ lastDownloaded: lastDownloaded(k) }));
  }),
  // backend pending: GET /artifactory/api/search/archive
  http.get("*/artifactory/api/search/archive", ({ request }) => {
    const url = new URL(request.url);
    const name = url.searchParams.get("name") ?? "";
    if (!name.trim()) return err(400, "The name parameter is required");
    const repos = url.searchParams.get("repos")?.split(",").filter(Boolean);
    const match = wildcardRegExp(name, true);
    const byEntry = new Map<string, string[]>();
    for (const [archive, entries] of Object.entries(mockArchiveEntries)) {
      if (!state.storage[archive] || (repos && !repos.includes(archive.split("/")[0]))) continue;
      for (const entry of entries.filter((e) => match.test(e.split("/").pop() ?? ""))) {
        byEntry.set(entry, [...(byEntry.get(entry) ?? []), `${url.origin}/artifactory/api/storage/${archive}`]);
      }
    }
    return HttpResponse.json({ results: [...byEntry].map(([entry, archiveUris]) => ({ entry, archiveUris })) });
  }),
  // backend pending: GET /artifactory/api/search/dependency (builds that used a file, by SHA-1)
  http.get("*/artifactory/api/search/dependency", ({ request }) => {
    const url = new URL(request.url);
    const sha1 = url.searchParams.get("sha1")?.toLowerCase();
    if (!sha1) return err(400, "sha1 is required");
    const used = Object.entries(state.properties).filter(
      ([k, p]) => state.storage[k]?.checksums?.sha1 === sha1 && p["build.name"]?.[0] && p["build.number"]?.[0],
    );
    return HttpResponse.json({
      results: used.map(([, p]) => ({ uri: `${url.origin}/artifactory/api/build/${p["build.name"][0]}/${p["build.number"][0]}` })),
    });
  }),
  // backend pending: GET /artifactory/api/search/pattern
  http.get("*/artifactory/api/search/pattern", ({ request }) => {
    const url = new URL(request.url);
    const pattern = url.searchParams.get("pattern") ?? "";
    const [repo, path] = pattern.split(":");
    if (!repo || path === undefined) return err(400, "Pattern must be <repo>:<path>");
    // `**/*x*` style patterns: match the part after the last `**/` anywhere in the path;
    // other patterns match the whole path (`*` and `?` wildcards).
    const tail = path.replace(/^.*\*\*\//, "");
    const match = wildcardMatcher(tail.replace(/^\*|\*$/g, ""));
    const whole = wildcardRegExp(path, true);
    const files = mockFiles
      .filter((f) => repo === "*" || f.startsWith(`${repo}/`))
      .map((f) => f.slice(f.indexOf("/") + 1))
      .filter((p) => (path.includes("**/") ? p.split("/").some((seg) => match(seg)) : whole.test(p)));
    return HttpResponse.json({ repoUri: `${url.origin}/artifactory/${repo}`, sourcePattern: pattern, files });
  }),
  // Arsenal: GET /artifactory/api/v1/packages/index (one page of the package index)
  http.get("*/artifactory/api/v1/packages/index", ({ request }) => {
    const url = new URL(request.url);
    return HttpResponse.json(packageIndexPage(mockPackages(url), url.searchParams));
  }),
  http.get("*/artifactory/api/v1/packages/index/recent", ({ request }) => {
    const url = new URL(request.url);
    return HttpResponse.json(recentReleases(mockPackages(url), Number(url.searchParams.get("limit") ?? 5)));
  }),
  // Arsenal: GET /artifactory/api/v1/packages/index/package (one package of the index)
  http.get("*/artifactory/api/v1/packages/index/package", ({ request }) => {
    const url = new URL(request.url);
    const q = url.searchParams;
    const pkg = mockPackages(url).find((p) => p.type === q.get("type") && p.name === q.get("name"));
    if (!pkg) return err(404, `No package ${q.get("name")} of type ${q.get("type")}`);
    return HttpResponse.json({ computedAt: new Date(0).toISOString(), ageSeconds: 0, refreshing: false, package: pkg });
  }),
  // backend pending: POST /artifactory/api/search/aql (items of the mock storage and builds; entries and archives are empty)
  http.post("*/artifactory/api/search/aql", async ({ request }) => {
    let q;
    try {
      q = parseAql(await request.text());
    } catch (e) {
      return err(400, e instanceof AqlParseError ? e.message : "Failed to parse query");
    }
    const domains: Record<string, () => AqlRow[]> = {
      items: () => searchableFiles().map(fileRow),
      builds: () => mockBuilds.map((b) => ({ name: b.name, number: "1", created: b.lastStarted })),
      entries: () => [],
      archives: () => [],
    };
    const rows = domains[q.domain];
    if (!rows) return err(400, `Unknown domain: ${q.domain}`);
    return HttpResponse.json(runAql(q, rows()));
  }),
  // backend pending: GET /artifactory/api/search/versions, GET /artifactory/api/search/latestVersion
  ...(["versions", "latestVersion"] as const).map((kind) =>
    http.get(`*/artifactory/api/search/${kind}`, ({ request }) => {
      const q = new URL(request.url).searchParams;
      const g = q.get("g") ?? "";
      const a = q.get("a") ?? "";
      const repos = (q.get("repos") ?? "").split(",").filter(Boolean);
      const prefix = `${g.replace(/\./g, "/")}/${a}/`;
      const versions = [
        ...new Set(
          Object.values(state.storage)
            .filter((i) => !i.children && (!repos.length || repos.includes(i.repo)) && i.path.startsWith(`/${prefix}`))
            .map((i) => i.path.slice(prefix.length + 1).split("/")[0]),
        ),
      ].sort((x, y) => y.localeCompare(x, undefined, { numeric: true }));
      if (versions.length === 0) return err(404, "Unable to find artifact versions");
      const results = versions.map((version) => ({ version, integration: /SNAPSHOT$/.test(version) }));
      if (kind === "versions") return HttpResponse.json({ results });
      const latest = results.find((r) => !r.integration) ?? results[0];
      return HttpResponse.text(latest.version);
    }),
  ),
  // backend pending: GET /artifactory/api/build
  http.get("*/artifactory/api/build", ({ request }) => {
    const project = new URL(request.url).searchParams.get("project");
    if (state.brokenBuilds.includes(`list:${project ?? ""}`)) return err(500, "Build list unavailable");
    const builds = state.builds
      .filter((b) => b.runs.length > 0 && (!project || b.projectKey === project))
      .map((b) => ({ uri: `/${encodeURIComponent(b.name)}`, lastStarted: b.runs[0].started }));
    return HttpResponse.json({ uri: `${new URL(request.url).origin}/artifactory/api/build`, builds });
  }),
  // backend pending: PUT /artifactory/api/build
  http.put("*/artifactory/api/build", async ({ request }) => {
    const project = new URL(request.url).searchParams.get("project") ?? undefined;
    let info: BuildInfo;
    try {
      info = JSON.parse(await request.text()) as BuildInfo;
    } catch {
      return err(400, "Malformed build info");
    }
    if (!info?.name || !info.number) return err(400, "Build name and number are required");
    let build = state.builds.find((b) => b.name === info.name && b.projectKey === project);
    if (!build) {
      build = { name: info.name, projectKey: project, runs: [] };
      state.builds.push(build);
    }
    build.runs = [info, ...build.runs.filter((r) => r.number !== info.number)].sort(
      (a, b) => (Date.parse(b.started ?? "") || 0) - (Date.parse(a.started ?? "") || 0),
    );
    state.buildCalls.push(`put:${info.name}/${info.number}${project ? `:${project}` : ""}`);
    return new HttpResponse(null, { status: 204 });
  }),
  // backend pending: POST /artifactory/api/build/delete
  http.post("*/artifactory/api/build/delete", async ({ request }) => {
    const body = (await request.json()) as BuildDeleteRequest;
    const build = findBuild(body.buildName, body.project);
    if (!build) return err(404, `Build ${body.buildName} not found`);
    const numbers = body.deleteAll ? build.runs.map((r) => r.number) : body.buildNumbers;
    const gone = build.runs.filter((r) => numbers.includes(r.number));
    if (gone.length === 0) return err(404, "None of the build numbers exist");
    build.runs = build.runs.filter((r) => !numbers.includes(r.number));
    state.buildCalls.push(`delete:${body.buildName}:${gone.map((r) => r.number).join(",")}${body.deleteArtifacts ? ":artifacts" : ""}${body.deleteAll ? ":all" : ""}`);
    return HttpResponse.text(`Successfully deleted ${gone.length} build(s)`);
  }),
  // backend pending: POST /artifactory/api/build/rename/{name}
  http.post("*/artifactory/api/build/rename/:name", ({ request, params }) => {
    const url = new URL(request.url);
    const to = url.searchParams.get("to")?.trim();
    const build = findBuild(String(params.name), url.searchParams.get("project") ?? undefined);
    if (!build) return err(404, `Build ${String(params.name)} not found`);
    if (!to) return err(400, "The new build name is required");
    if (state.builds.some((b) => b !== build && b.name === to && b.projectKey === build.projectKey)) return err(409, `Build ${to} already exists`);
    state.buildCalls.push(`rename:${build.name}:${to}`);
    build.name = to;
    build.runs = build.runs.map((r) => ({ ...r, name: to }));
    return HttpResponse.text("Build renamed");
  }),
  // backend pending: POST /artifactory/api/build/retention/{name} (REQ-CLI-047)
  http.post("*/artifactory/api/build/retention/:name", async ({ request, params }) => {
    const build = findBuild(String(params.name), new URL(request.url).searchParams.get("project") ?? undefined);
    if (!build) return err(404, `Build ${String(params.name)} not found`);
    const body = (await request.json()) as BuildRetentionRequest;
    if (!(Number(body.count) >= 1)) return err(400, "Count needs to be a positive number");
    build.runs = build.runs.slice(0, Number(body.count));
    state.buildCalls.push(`retention:${build.name}:${body.count}${body.deleteBuildArtifacts ? ":artifacts" : ""}`);
    return new HttpResponse(null, { status: 204 });
  }),
  // backend pending: GET /artifactory/api/build/{name}, GET /artifactory/api/build/{name}/{number}
  http.get("*/artifactory/api/build/:name", ({ request, params }) => {
    const url = new URL(request.url);
    const name = String(params.name);
    if (state.brokenBuilds.includes(`runs:${name}`)) return err(500, "Build runs unavailable");
    const build = findBuild(name, url.searchParams.get("project") ?? undefined);
    if (!build || build.runs.length === 0) return err(404, `No build was found for build name: ${name}`);
    return HttpResponse.json({
      uri: url.origin + url.pathname,
      buildsNumbers: build.runs.map((r) => ({ uri: `/${encodeURIComponent(r.number)}`, started: r.started })),
    });
  }),
  http.get("*/artifactory/api/build/:name/:number", ({ request, params }) => {
    const url = new URL(request.url);
    const [name, number] = [String(params.name), String(params.number)];
    if (state.brokenBuilds.includes(`run:${name}/${number}`)) return err(500, "Build info unavailable");
    const build = findBuild(name, url.searchParams.get("project") ?? undefined);
    const info = build?.runs.find((r) => r.number === number);
    if (!info) return err(404, `No build was found for build name: ${name}, build number: ${number}`);
    const other = url.searchParams.get("diff");
    if (other !== null) {
      // backend pending: GET /artifactory/api/build/{name}/{number}?diff={other}
      if (state.brokenBuilds.includes(`diff:${name}/${number}`)) return err(500, "Build diff unavailable");
      const base = build?.runs.find((r) => r.number === other);
      if (!base) return err(404, `No build was found for build name: ${name}, build number: ${other}`);
      return HttpResponse.json(mockBuildDiff(info, base));
    }
    return HttpResponse.json({ uri: url.origin + url.pathname, buildInfo: info });
  }),
  // backend pending: POST /artifactory/api/build/promote/{name}/{number}
  http.post("*/artifactory/api/build/promote/:name/:number", async ({ request, params }) => {
    const url = new URL(request.url);
    const [name, number] = [String(params.name), String(params.number)];
    const info = findBuild(name, url.searchParams.get("project") ?? undefined)?.runs.find((r) => r.number === number);
    if (!info) return err(404, `Cannot find build ${name}/${number}`);
    const body = (await request.json()) as BuildPromotionRequest;
    if (!body.status) return err(400, "Status is required");
    if (body.targetRepo && !state.repos.some((r) => r.key === body.targetRepo)) {
      return HttpResponse.json({ messages: [{ level: "ERROR", message: `Cannot find target repository ${body.targetRepo}` }] }, { status: 409 });
    }
    state.buildCalls.push(`promote:${name}/${number}:${body.status}:${body.targetRepo ?? ""}${body.copy ? ":copy" : ":move"}${body.dryRun ? ":dry" : ""}`);
    if (!body.dryRun) {
      info.statuses = [
        ...(info.statuses ?? []),
        { status: body.status, comment: body.comment, repository: body.targetRepo, timestamp: new Date().toISOString(), user: "admin" },
      ];
    }
    return HttpResponse.json({ messages: [] });
  }),
  // backend pending: POST /artifactory/api/archive/buildArtifacts
  http.post("*/artifactory/api/archive/buildArtifacts", async ({ request }) => {
    const body = (await request.json()) as { buildName?: string; buildNumber?: string; archiveType?: string };
    if (!body.buildName || !body.buildNumber) return err(400, "buildName and buildNumber are required");
    if (!(mockBuildArtifacts[body.buildName] ?? []).length) return err(404, "Could not find any build artifacts for build");
    state.buildCalls.push(`archive:${body.buildName}/${body.buildNumber}:${body.archiveType}`);
    return new HttpResponse(new Uint8Array([0x50, 0x4b, 0x05, 0x06, ...new Array(18).fill(0)]), { headers: { "Content-Type": "application/zip" } });
  }),
  // backend pending: POST /artifactory/api/checksum/sha256
  http.post("*/artifactory/api/checksum/sha256", async ({ request }) => {
    const body = (await request.json()) as { repoKey?: string; path?: string };
    const key = `${body.repoKey}/${(body.path ?? "").replace(/^\/+/, "")}`;
    if (!state.storage[key]) return err(404, "Unable to find item");
    state.sha256[key] = "a".repeat(64);
    return HttpResponse.text("OK");
  }),
  // backend pending: POST /artifactory/api/maven/generatePom/{repo}/{jarPath}
  http.post("*/artifactory/api/maven/generatePom/*", ({ request }) => {
    const rest = decodeURIComponent(new URL(request.url).pathname.replace(/^.*\/api\/maven\/generatePom\//, ""));
    const [repo = "", ...segs] = rest.split("/");
    const jar = segs.join("/");
    if (!state.storage[`${repo}/${jar}`]) return err(404, `Could not find ${repo}/${jar}`);
    const pom = jar.replace(/\.jar$/i, ".pom");
    if (!state.storage[`${repo}/${pom}`]) storeFile(repo, pom, 512, {}, {});
    return new HttpResponse(null, { status: 200 });
  }),
  // backend pending: POST /artifactory/api/search/buildArtifacts
  http.post("*/artifactory/api/search/buildArtifacts", async ({ request }) => {
    const body = (await request.json()) as { buildName?: string; buildNumber?: string; repos?: string[] };
    if (!body.buildName || !body.buildNumber) return err(400, "buildName and buildNumber are required");
    const origin = new URL(request.url).origin;
    const files = (mockBuildArtifacts[body.buildName] ?? []).filter((f) => !body.repos?.length || body.repos.includes(f.split("/")[0]));
    if (files.length === 0) return err(404, "Could not find any build artifacts for build");
    return HttpResponse.json({ results: files.map((f) => ({ downloadUri: `${origin}/artifactory/${f}` })) });
  }),
  // backend pending (task 5.3 read-only fallback): GET /artifactory/api/v2/security/permissions
  http.get("*/artifactory/api/v2/security/permissions", () =>
    HttpResponse.json(state.permissions.map((p) => ({ name: p.name, uri: `/artifactory/api/v2/security/permissions/${p.name}` }))),
  ),
  http.get("*/artifactory/api/v2/security/permissions/:kind/:name", ({ params }) => {
    const kind = params.kind as string;
    if (kind !== "users" && kind !== "groups") return err(404, "Not found");
    if (!state.isAdmin) return err(403, "Forbidden");
    // Groups come from the administration state (task 5.2); a known group may have no targets.
    if (kind === "groups") {
      const name = params.name as string;
      return state.groups.some((g) => g.name === name) ? HttpResponse.json(mockPrincipalPermissions("groups", name) ?? []) : err(404, `Group ${name} not found`);
    }
    const list = mockPrincipalPermissions(kind, params.name as string);
    return list ? HttpResponse.json(list) : err(404, `${kind === "users" ? "User" : "Group"} ${params.name} not found`);
  }),
  // backend pending: GET /artifactory/api/security/keypair
  http.get("*/artifactory/api/security/keypair", () =>
    state.brokenKeys ? err(500, "Key pairs unavailable") : HttpResponse.json(state.keyPairs.map(({ pairName, pairType, alias }) => ({ pairName, pairType, alias }))),
  ),
  http.get("*/artifactory/api/security/users", () =>
    HttpResponse.json([{ name: "admin", realm: "internal" }, { name: "anonymous", realm: "internal" }]),
  ),

  // backend pending: GET /artifactory/api/pypi/{repo}/pypi/{pkg}/{ver}/json
  http.get("*/artifactory/api/pypi/:repo/pypi/:pkg/:ver/json", ({ params }) => {
    const info = mockPypi[`${params.repo}/${params.pkg}/${params.ver}`];
    return info ? HttpResponse.json(info) : err(404, "Package not found");
  }),
  // backend pending: GET /artifactory/api/docker/{repo}/v2/{image}/tags/list
  http.get("*/artifactory/api/docker/:repo/v2/*", ({ request, params }) => {
    const rest = decodeURIComponent(new URL(request.url).pathname.replace(/^.*\/artifactory\/api\/docker\/[^/]+\/v2\//, ""));
    if (!rest.endsWith("/tags/list")) return err(404, "Not found");
    const image = rest.slice(0, -"/tags/list".length);
    const children = state.storage[`${params.repo}/${image}`]?.children;
    if (!children) return HttpResponse.json({ errors: [{ code: "NAME_UNKNOWN", message: "repository name not known to registry" }] }, { status: 404 });
    const tags = children
      .filter((c) => c.folder && !c.uri.startsWith("/sha256:"))
      .map((c) => c.uri.slice(1))
      .filter((tag) => state.storage[`${params.repo}/${image}/${tag}`]?.children?.some((f) => /^\/(list\.)?manifest\.json$/.test(f.uri)))
      .sort();
    return HttpResponse.json({ name: image, tags });
  }),

  // --- /access/api/v2/users (task 5.1) ---
  // backend pending: every user call below (msw only)
  http.get("*/access/api/v2/users", ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const start = Number(new URL(request.url).searchParams.get("cursor") ?? 0);
    const slice = state.users.slice(start, start + state.usersPageSize);
    const next = start + state.usersPageSize;
    return HttpResponse.json({
      users: slice.map((u) => ({ username: u.username, email: u.email, uri: `/access/api/v2/users/${u.username}`, realm: u.realm, status: u.status, admin: u.admin })),
      ...(next < state.users.length ? { cursor: String(next) } : {}),
    });
  }),
  http.post("*/access/api/v2/users/expire_password_for_all_users", () => {
    for (const u of state.users) if (u.status === "enabled") u.status = "password_expired";
    state.userCalls.push("expireAll");
    return new HttpResponse(null, { status: 204 });
  }),
  http.post("*/access/api/v2/users/unexpire_password_for_all_users", () => {
    for (const u of state.users) if (u.status === "password_expired") u.status = "enabled";
    state.userCalls.push("unexpireAll");
    return new HttpResponse(null, { status: 204 });
  }),
  http.get("*/access/api/v2/users/:name", ({ params }) => {
    const u = state.users.find((x) => x.username === params.name);
    return u ? HttpResponse.json(u) : err(404, `User '${String(params.name)}' not found`);
  }),
  http.post("*/access/api/v2/users", async ({ request }) => {
    const body = (await request.json()) as AccessUser & { password?: string };
    if (!body.email?.includes("@")) return err(400, "A valid email is required");
    const { password, ...user } = body;
    if (state.users.some((x) => x.username === user.username)) return err(409, `User '${user.username}' already exists`);
    const next: AccessUser = { realm: "internal", status: "enabled", ...user };
    if (password) state.passwords[next.username] = password;
    state.users.push(next);
    return HttpResponse.json(next, { status: 201 });
  }),
  http.patch("*/access/api/v2/users/:name/groups", async ({ params, request }) => {
    const u = state.users.find((x) => x.username === params.name);
    if (!u) return err(404, `User '${String(params.name)}' not found`);
    const { add = [], remove = [] } = (await request.json()) as { add?: string[]; remove?: string[] };
    u.groups = [...new Set([...(u.groups ?? []).filter((g) => !remove.includes(g)), ...add])];
    state.userCalls.push(`groups:${u.username}:${[...add.map((g) => `+${g}`), ...remove.map((g) => `-${g}`)].join(",")}`);
    return HttpResponse.json({ username: u.username, groups: u.groups });
  }),
  http.patch("*/access/api/v2/users/:name", async ({ params, request }) => {
    const u = state.users.find((x) => x.username === params.name);
    if (!u) return err(404, `User '${String(params.name)}' not found`);
    Object.assign(u, (await request.json()) as Partial<AccessUser>);
    return HttpResponse.json(u);
  }),
  http.delete("*/access/api/v2/users/:name", ({ params }) => {
    if (params.name === mockUser.username) return err(400, "You cannot delete your own user");
    const before = state.users.length;
    state.users = state.users.filter((x) => x.username !== params.name);
    return state.users.length < before ? new HttpResponse(null, { status: 204 }) : err(404, `User '${String(params.name)}' not found`);
  }),
  http.put("*/access/api/v2/users/:name/password", async ({ params, request }) => {
    const { password } = (await request.json()) as { password?: string };
    if (!password || password.length < 8) return err(400, "The password must have at least 8 characters");
    state.passwords[String(params.name)] = password;
    return new HttpResponse(null, { status: 204 });
  }),
  http.post("*/access/api/v2/users/:name/password/expire", ({ params }) => {
    const u = state.users.find((x) => x.username === params.name);
    if (!u) return err(404, `User '${String(params.name)}' not found`);
    u.status = "password_expired";
    state.userCalls.push(`expire:${u.username}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.post("*/access/api/v2/users/:name/unlock", ({ params }) => {
    state.lockedUsers = state.lockedUsers.filter((n) => n !== params.name);
    state.userCalls.push(`unlock:${String(params.name)}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.get("*/artifactory/api/security/lockedUsers", () => (state.isAdmin ? HttpResponse.json(state.lockedUsers) : err(403, "Forbidden"))),
  http.post("*/artifactory/api/security/unlockAllUsers", () => {
    state.lockedUsers = [];
    state.userCalls.push("unlockAll");
    return new HttpResponse(null, { status: 204 });
  }),

  // --- /access/api/v2/groups (task 5.2) ---
  // backend pending: every group call below (msw only)
  http.get("*/access/api/v2/groups", ({ request }) => {
    if (!state.isAdmin) return err(403, "Forbidden");
    const start = Number(new URL(request.url).searchParams.get("cursor") ?? 0);
    const next = start + state.groupsPageSize;
    return HttpResponse.json({
      groups: state.groups.slice(start, next).map((g) => ({ group_name: g.name, uri: `/access/api/v2/groups/${g.name}` })),
      ...(next < state.groups.length ? { cursor: String(next) } : {}),
    });
  }),
  http.post("*/access/api/v2/groups", async ({ request }) => {
    const body = (await request.json()) as AccessGroup;
    if (!body.name?.trim()) return err(400, "A group name is required");
    if (state.groups.some((g) => g.name === body.name)) return err(409, `Group '${body.name}' already exists`);
    if (body.auto_join && body.admin_privileges) return err(400, "An admin group cannot be auto-join");
    const group: AccessGroup = { ...body, realm: "internal", members: body.members ?? [] };
    state.groups.push(group);
    return HttpResponse.json(group, { status: 201 });
  }),
  http.get("*/access/api/v2/groups/:name", ({ params }) => {
    if (state.brokenGroups.includes(params.name as string)) return err(500, "Group store unavailable");
    const g = state.groups.find((x) => x.name === params.name);
    return g ? HttpResponse.json(g) : err(404, `Group '${String(params.name)}' not found`);
  }),
  http.patch("*/access/api/v2/groups/:name/members", async ({ params, request }) => {
    const g = state.groups.find((x) => x.name === params.name);
    if (!g) return err(404, `Group '${String(params.name)}' not found`);
    const { add = [], remove = [] } = (await request.json()) as { add?: string[]; remove?: string[] };
    const unknown = add.filter((u) => !state.users.some((x) => x.username === u));
    if (unknown.length) return err(400, `Unknown users: ${unknown.join(", ")}`);
    g.members = [...new Set([...(g.members ?? []).filter((m) => !remove.includes(m)), ...add])];
    state.groupCalls.push(`members:${g.name}:${[...add.map((u) => `+${u}`), ...remove.map((u) => `-${u}`)].join(",")}`);
    return HttpResponse.json({ members: g.members });
  }),
  http.patch("*/access/api/v2/groups/:name", async ({ params, request }) => {
    const g = state.groups.find((x) => x.name === params.name);
    if (!g) return err(404, `Group '${String(params.name)}' not found`);
    const body = (await request.json()) as Partial<AccessGroup>;
    const next = { ...g, ...body };
    if (next.auto_join && next.admin_privileges) return err(400, "An admin group cannot be auto-join");
    Object.assign(g, body);
    state.groupCalls.push(`patch:${g.name}:${Object.keys(body).sort().join(",")}`);
    return HttpResponse.json(g);
  }),
  http.delete("*/access/api/v2/groups/:name", ({ params }) => {
    if (params.name === "readers") return err(409, "Group 'readers' is used by permission targets");
    const before = state.groups.length;
    state.groups = state.groups.filter((x) => x.name !== params.name);
    return state.groups.length < before ? new HttpResponse(null, { status: 204 }) : err(404, `Group '${String(params.name)}' not found`);
  }),

  // --- /access/api/v1/roles (task 5.6) ---
  // backend pending: every role call below (msw only)
  http.get("*/access/api/v1/roles", () => (state.isAdmin ? HttpResponse.json(state.roles) : err(403, "Forbidden"))),
  http.post("*/access/api/v1/roles", async ({ request }) => {
    const body = (await request.json()) as GlobalRole;
    if (!body.name?.trim()) return err(400, "A role name is required");
    if (state.roles.some((r) => r.name.toLowerCase() === body.name.toLowerCase())) return err(409, `Role '${body.name}' already exists`);
    if (!body.environments?.length) return err(400, "A role needs at least one environment");
    const unknownEnv = body.environments.filter((e) => !["DEV", "PROD"].includes(e));
    if (unknownEnv.length) return err(400, `Unknown environments: ${unknownEnv.join(", ")}`);
    state.roles.push(body);
    state.roleCalls.push(`post:${body.name}`);
    return HttpResponse.json(body, { status: 201 });
  }),
  http.get("*/access/api/v1/roles/:name", ({ params }) => {
    const r = state.roles.find((x) => x.name === params.name);
    return r ? HttpResponse.json(r) : err(404, `Role '${String(params.name)}' not found`);
  }),
  http.put("*/access/api/v1/roles/:name", async ({ params, request }) => {
    const i = state.roles.findIndex((x) => x.name === params.name);
    if (i < 0) return err(404, `Role '${String(params.name)}' not found`);
    if (!state.roles[i].type?.startsWith("CUSTOM")) return err(403, "Predefined roles cannot be changed");
    const body = (await request.json()) as GlobalRole;
    state.roles[i] = { ...body, name: state.roles[i].name };
    state.roleCalls.push(`put:${state.roles[i].name}`);
    return HttpResponse.json(state.roles[i]);
  }),
  http.delete("*/access/api/v1/roles/:name", ({ params }) => {
    const r = state.roles.find((x) => x.name === params.name);
    if (!r) return err(404, `Role '${String(params.name)}' not found`);
    if (!r.type?.startsWith("CUSTOM")) return err(403, "Predefined roles cannot be deleted");
    if (r.name === "In use") return err(409, "Role 'In use' is assigned in projects");
    state.roles = state.roles.filter((x) => x !== r);
    state.roleCalls.push(`delete:${r.name}`);
    return new HttpResponse(null, { status: 204 });
  }),

  // backend pending (task 5.7): GET /artifactory/api/system/security, GET/PATCH /access/api/v1/config/security/password_policy,
  // GET /access/api/v1/config/security/user_lock_policy, GET /artifactory/api/security/userLockPolicy,
  // GET /access/api/v1/config/security/authentication/basic_authentication_enabled,
  // PUT /artifactory/api/security/configuration/passwordExpirationPolicy
  http.get("*/artifactory/api/system/security", () =>
    state.systemSecurity === null ? err(500, "Security configuration unavailable") : HttpResponse.text(state.systemSecurity, { headers: { "Content-Type": "application/xml" } }),
  ),
  http.get("*/access/api/v1/config/security/password_policy", () =>
    state.passwordPolicy ? HttpResponse.json(state.passwordPolicy) : err(500, "Password policy unavailable"),
  ),
  http.patch("*/access/api/v1/config/security/password_policy", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Only an administrator can change the password policy");
    const body = (await request.json()) as Record<string, unknown>;
    state.securityCalls.push(`patch-policy:${JSON.stringify(body)}`);
    if (typeof body.length === "number" && body.length > 64) return err(400, "length must not exceed 64");
    state.passwordPolicy = { ...(state.passwordPolicy ?? {}), ...body };
    return new HttpResponse(null, { status: 204 });
  }),
  http.get("*/access/api/v1/config/security/user_lock_policy", () =>
    state.accessLockPolicy ? HttpResponse.json(state.accessLockPolicy) : err(404, "Not found"),
  ),
  http.get("*/artifactory/api/security/userLockPolicy", () =>
    state.classicLockPolicy ? HttpResponse.json(state.classicLockPolicy) : err(500, "Lock policy unavailable"),
  ),
  http.get("*/access/api/v1/config/security/authentication/basic_authentication_enabled", () =>
    state.basicAuthentication === null ? err(500, "Unavailable") : HttpResponse.json(state.basicAuthentication),
  ),
  http.put("*/artifactory/api/security/configuration/passwordExpirationPolicy", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Only an administrator can change the expiration policy");
    const body = (await request.json()) as Record<string, unknown>;
    state.securityCalls.push(`put-expiry:${JSON.stringify(body)}`);
    if (typeof body.passwordMaxAge === "number" && body.passwordMaxAge > 365) return err(400, "passwordMaxAge must not exceed 365");
    state.passwordExpirationPolicy = body;
    return HttpResponse.json(body);
  }),

  // backend pending (task 5.5): GET /artifactory/api/security/configuration/passwordExpirationPolicy,
  // POST /artifactory/api/security/users/authorization/changePassword
  http.get("*/artifactory/api/security/configuration/passwordExpirationPolicy", () =>
    state.passwordExpirationPolicy ? HttpResponse.json(state.passwordExpirationPolicy) : err(500, "Policy unavailable"),
  ),
  http.post("*/artifactory/api/security/users/authorization/changePassword", async ({ request }) => {
    const body = (await request.json()) as { userName?: string; oldPassword?: string; newPassword1?: string; newPassword2?: string };
    state.lastPasswordChange = body;
    if (body.userName !== (state.isAdmin ? "admin" : "dev")) return err(403, "You can only change your own password");
    if (body.oldPassword !== state.password) return err(400, "The current password is incorrect");
    if (!body.newPassword1 || body.newPassword1 !== body.newPassword2) return err(400, "The new passwords do not match");
    if (body.newPassword1.length < 8) return err(400, "The password must be at least 8 characters long");
    state.password = body.newPassword1;
    return HttpResponse.text("Password has been successfully changed");
  }),

  // --- /access/api/v1 ---
  // backend pending (task 6.4): GET/POST /access/api/v1/environments, POST .../environments/{name}/rename,
  // DELETE .../environments/{name}, and the same under /access/api/v1/projects/{key}/environments
  // (before the generic project member and role routes, which would match these paths).
  ...environmentHandlers("*/access/api/v1/environments", () => undefined),
  ...environmentHandlers("*/access/api/v1/projects/:key/environments", (params) => String(params.key)),
  // backend pending (task 6.1): GET/POST /access/api/v1/projects, GET/PUT/DELETE /access/api/v1/projects/{key},
  // GET /access/api/v1/projects/_/repositories/{repo}
  http.get("*/access/api/v1/projects", () => HttpResponse.json(state.projects)),
  http.get("*/access/api/v1/projects/_/repositories/:repo", ({ params }) => {
    const key = String(params.repo);
    if (state.brokenRepoLookups.includes(key)) return err(500, `Could not read the project of '${key}'`);
    const repo = state.repos.find((r) => r.key === key);
    if (!repo) return err(404, `Repository '${key}' not found`);
    return repo.projectKey ? HttpResponse.json({ project_key: repo.projectKey }) : err(404, `Repository '${key}' is not assigned to a project`);
  }),
  // backend pending (task 6.3): PUT/DELETE /access/api/v1/projects/_/attach/repositories/{repo}[/{project}],
  // PUT/DELETE /access/api/v1/projects/_/share/repositories/{repo}/{project},
  // GET /artifactory/api/admin/projects/{key}/connectableRepos, GET /artifactory/api/admin/repositories/{repo}/projectScopedConsumers
  http.put("*/access/api/v1/projects/_/attach/repositories/:repo/:project", ({ params }) => {
    if (!state.isAdmin) return err(403, "Only an administrator can assign repositories");
    const [key, project] = [String(params.repo), String(params.project)];
    const repo = state.repos.find((r) => r.key === key);
    if (!repo) return err(404, `Repository '${key}' not found`);
    if (!state.projects.some((p) => p.project_key === project)) return err(404, `Project '${project}' not found`);
    if (repo.projectKey) return err(409, `Repository '${key}' is already assigned to project '${repo.projectKey}'`);
    repo.projectKey = project;
    state.sharingCalls.push(`attach:${key}:${project}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.delete("*/access/api/v1/projects/_/attach/repositories/:repo", ({ params }) => {
    if (!state.isAdmin) return err(403, "Only an administrator can unassign repositories");
    const key = String(params.repo);
    const repo = state.repos.find((r) => r.key === key);
    if (!repo) return err(404, `Repository '${key}' not found`);
    if (!repo.projectKey) return err(400, `Repository '${key}' is not assigned to a project`);
    delete repo.projectKey;
    delete state.repoShares[key];
    state.sharingCalls.push(`detach:${key}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.put("*/access/api/v1/projects/_/share/repositories/:repo/:project", ({ params, request }) => {
    if (!state.isAdmin) return err(403, "Only an administrator can share repositories");
    const [key, project] = [String(params.repo), String(params.project)];
    const repo = state.repos.find((r) => r.key === key);
    if (!repo) return err(404, `Repository '${key}' not found`);
    if (!state.projects.some((p) => p.project_key === project)) return err(404, `Project '${project}' not found`);
    if (!repo.projectKey) return err(400, `Repository '${key}' belongs to no project; only project repositories can be shared`);
    if (repo.projectKey === project) return err(400, `Repository '${key}' already belongs to project '${project}'`);
    const readOnly = new URL(request.url).searchParams.get("readOnly") === "true";
    const shares = (state.repoShares[key] ??= []);
    const existing = shares.find((x) => x.project === project);
    if (existing) existing.readOnly = readOnly;
    else shares.push({ project, readOnly, sharedAt: "2026-11-22T10:00:00.000Z" });
    state.sharingCalls.push(`share:${key}:${project}:${readOnly ? "read" : "annotate"}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.delete("*/access/api/v1/projects/_/share/repositories/:repo/:project", ({ params }) => {
    if (!state.isAdmin) return err(403, "Only an administrator can stop sharing repositories");
    const [key, project] = [String(params.repo), String(params.project)];
    const shares = state.repoShares[key] ?? [];
    if (!shares.some((x) => x.project === project)) return err(404, `Repository '${key}' is not shared with project '${project}'`);
    state.repoShares[key] = shares.filter((x) => x.project !== project);
    state.sharingCalls.push(`unshare:${key}:${project}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.get("*/artifactory/api/admin/projects/:key/connectableRepos", ({ params }) => {
    const project = String(params.key);
    if (!state.projects.some((p) => p.project_key === project)) return err(404, `Project '${project}' not found`);
    return HttpResponse.json(
      state.repos.flatMap((r) =>
        (state.repoShares[r.key] ?? [])
          .filter((x) => x.project === project)
          .map((x) => ({
            repoKey: r.key,
            repoType: r.rclass.toUpperCase(),
            packageType: r.packageType,
            sourceProjectKey: r.projectKey,
            sharedDate: x.sharedAt,
            readOnly: x.readOnly,
            internalRemote: x.internalRemote ?? false,
          })),
      ),
    );
  }),
  http.get("*/artifactory/api/admin/repositories/:repo/projectScopedConsumers", ({ params }) => {
    const key = String(params.repo);
    if (!state.repos.some((r) => r.key === key)) return err(404, `Repository '${key}' not found`);
    return HttpResponse.json((state.repoShares[key] ?? []).map((x) => ({ projectKey: x.project, readOnly: x.readOnly, sharedDate: x.sharedAt })));
  }),
  http.post("*/access/api/v1/projects", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Only an administrator can create projects");
    const body = (await request.json()) as ProjectBody;
    const key = body.project_key ?? "";
    if (!body.display_name?.trim()) return err(400, "display_name is required");
    if (!/^[a-z][a-z0-9]{1,31}$/.test(key)) return err(400, `Invalid project key '${key}'`);
    if (state.projects.some((p) => p.project_key === key)) return err(409, `Project '${key}' already exists`);
    if (state.projects.some((p) => p.display_name?.toLowerCase() === body.display_name!.trim().toLowerCase()))
      return err(409, `A project named '${body.display_name}' already exists`);
    if ((body.storage_quota_bytes ?? -1) > 1024 ** 5) return err(400, "storage_quota_bytes exceeds the allowed maximum");
    const created = { ...body, project_key: key } as Project;
    state.projects.push(created);
    state.projectCalls.push(`post:${key}`);
    return HttpResponse.json(created, { status: 201 });
  }),
  // backend pending (task 6.2): GET /access/api/v1/projects/{key}/users|groups, PUT/DELETE .../users|groups/{name},
  // GET/POST /access/api/v1/projects/{key}/roles, GET/PUT/DELETE .../roles/{role}
  http.get("*/access/api/v1/projects/:key/:kind", ({ params }) => {
    const key = String(params.key);
    const kind = String(params.kind);
    if (!state.projects.some((p) => p.project_key === key)) return err(404, `Project '${key}' not found`);
    if (state.brokenProjectLists.includes(key)) return err(500, `Could not read the ${kind} of '${key}'`);
    if (kind === "roles") return HttpResponse.json(projectRolesOf(key));
    if (kind !== "users" && kind !== "groups") return err(404, "Not found");
    return HttpResponse.json({ members: state.projectMembers[key]?.[kind] ?? [] });
  }),
  http.put("*/access/api/v1/projects/:key/:kind/:name", async ({ params, request }) => {
    const key = String(params.key);
    const kind = String(params.kind);
    const name = String(params.name);
    if (!state.projects.some((p) => p.project_key === key)) return err(404, `Project '${key}' not found`);
    if (kind === "roles") {
      const own = state.projectRoles[key] ?? [];
      const i = own.findIndex((r) => r.name === name);
      if (i < 0) return projectRolesOf(key).some((r) => r.name === name) ? err(403, `Role '${name}' is not a project role`) : err(404, `Role '${name}' not found`);
      const body = (await request.json()) as GlobalRole;
      own[i] = { ...body, name, type: "CUSTOM" };
      state.projectMemberCalls.push(`put-role:${key}:${name}`);
      return HttpResponse.json(own[i]);
    }
    if (kind !== "users" && kind !== "groups") return err(404, "Not found");
    const body = (await request.json()) as ProjectMember;
    const known = kind === "users" ? state.users.some((u) => u.username === name) : state.groups.some((g) => g.name === name);
    if (!known) return err(404, `${kind === "users" ? "User" : "Group"} '${name}' not found`);
    if (!body.roles?.length) return err(400, "A member needs at least one role");
    const roleNames = projectRolesOf(key).map((r) => r.name);
    const unknown = body.roles.filter((r) => !roleNames.includes(r));
    if (unknown.length) return err(400, `Unknown roles: ${unknown.join(", ")}`);
    const lists = (state.projectMembers[key] ??= { users: [], groups: [] });
    const member = { name, roles: [...body.roles] };
    const i = lists[kind].findIndex((m) => m.name === name);
    if (i < 0) lists[kind].push(member);
    else lists[kind][i] = member;
    state.projectMemberCalls.push(`put-${kind}:${key}:${name}:${body.roles.join(",")}`);
    return HttpResponse.json(member);
  }),
  http.delete("*/access/api/v1/projects/:key/:kind/:name", ({ params }) => {
    const key = String(params.key);
    const kind = String(params.kind);
    const name = String(params.name);
    if (kind === "roles") {
      const own = state.projectRoles[key] ?? [];
      if (!own.some((r) => r.name === name)) return err(404, `Role '${name}' not found`);
      const used = Object.values(state.projectMembers[key] ?? {}).some((l) => l.some((m) => m.roles?.includes(name)));
      if (used) return err(409, `Role '${name}' is still assigned to members`);
      state.projectRoles[key] = own.filter((r) => r.name !== name);
      state.projectMemberCalls.push(`delete-role:${key}:${name}`);
      return new HttpResponse(null, { status: 204 });
    }
    if (kind !== "users" && kind !== "groups") return err(404, "Not found");
    const list = state.projectMembers[key]?.[kind] ?? [];
    if (!list.some((m) => m.name === name)) return err(404, `'${name}' is not a member of '${key}'`);
    state.projectMembers[key][kind] = list.filter((m) => m.name !== name);
    state.projectMemberCalls.push(`delete-${kind}:${key}:${name}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.get("*/access/api/v1/projects/:key/roles/:name", ({ params }) => {
    const r = projectRolesOf(String(params.key)).find((x) => x.name === params.name);
    return r ? HttpResponse.json(r) : err(404, `Role '${String(params.name)}' not found`);
  }),
  http.post("*/access/api/v1/projects/:key/roles", async ({ params, request }) => {
    const key = String(params.key);
    if (!state.projects.some((p) => p.project_key === key)) return err(404, `Project '${key}' not found`);
    const body = (await request.json()) as GlobalRole;
    if (!body.name?.trim()) return err(400, "A role name is required");
    if (projectRolesOf(key).some((r) => r.name.toLowerCase() === body.name.toLowerCase())) return err(409, `Role '${body.name}' already exists`);
    if (!body.environments?.length) return err(400, "A role needs at least one environment");
    const unknownEnv = body.environments.filter((e) => !["DEV", "PROD"].includes(e));
    if (unknownEnv.length) return err(400, `Unknown environments: ${unknownEnv.join(", ")}`);
    const created = { ...body, type: "CUSTOM" };
    (state.projectRoles[key] ??= []).push(created);
    state.projectMemberCalls.push(`post-role:${key}:${body.name}:${body.type ?? ""}`);
    return HttpResponse.json(created, { status: 201 });
  }),
  http.get("*/access/api/v1/projects/:key", ({ params }) => {
    const p = state.projects.find((x) => x.project_key === params.key);
    return p ? HttpResponse.json(p) : err(404, `Project '${String(params.key)}' not found`);
  }),
  http.put("*/access/api/v1/projects/:key", async ({ params, request }) => {
    const i = state.projects.findIndex((x) => x.project_key === params.key);
    if (i < 0) return err(404, `Project '${String(params.key)}' not found`);
    const body = (await request.json()) as ProjectBody;
    if (body.display_name !== undefined && !body.display_name.trim()) return err(400, "display_name must not be empty");
    if ((body.storage_quota_bytes ?? -1) > 1024 ** 5) return err(400, "storage_quota_bytes exceeds the allowed maximum");
    state.projects[i] = { ...state.projects[i], ...body, project_key: state.projects[i].project_key };
    state.projectCalls.push(`put:${state.projects[i].project_key}:${Object.keys(body).sort().join(",")}`);
    return HttpResponse.json(state.projects[i]);
  }),
  http.delete("*/access/api/v1/projects/:key", ({ params }) => {
    const key = String(params.key);
    if (!state.projects.some((p) => p.project_key === key)) return err(404, `Project '${key}' not found`);
    if (state.repos.some((r) => r.projectKey === key)) return err(409, `Project '${key}' still has repositories assigned`);
    state.projects = state.projects.filter((p) => p.project_key !== key);
    state.projectCalls.push(`delete:${key}`);
    return new HttpResponse(null, { status: 204 });
  }),
  // backend pending (task 5.4): GET /access/api/v1/config/token/default_expiry, DELETE /access/api/v1/tokens/revoke
  http.get("*/access/api/v1/config/token/default_expiry", () =>
    state.tokenDefaultExpiry === null ? err(500, "Token configuration unavailable") : HttpResponse.json({ default_expiry: state.tokenDefaultExpiry }),
  ),
  // backend pending (task 5.5): GET /access/api/v1/tokens?subject=me
  http.get("*/access/api/v1/tokens", ({ request }) => {
    const me = state.isAdmin ? "admin" : "dev";
    const own = new URL(request.url).searchParams.get("subject") === "me" || !state.isAdmin;
    return HttpResponse.json({ tokens: own ? state.tokens.filter((t) => t.subject.split("/").pop() === me) : state.tokens });
  }),
  http.post("*/access/api/v1/tokens", async ({ request }) => {
    const body = (await request.json()) as {
      description?: string;
      scope?: string;
      username?: string;
      expires_in?: number;
      refreshable?: boolean;
    };
    state.lastTokenRequest = body as Record<string, unknown>;
    const scope = body.scope ?? "applied-permissions/user";
    if (!state.isAdmin && (scope.includes("/admin") || (body.username && body.username !== "dev"))) {
      return err(403, "Only an administrator can issue this token");
    }
    if (body.expires_in !== undefined && (!Number.isInteger(body.expires_in) || body.expires_in < 0)) {
      return err(400, "expires_in must be a non-negative integer");
    }
    if (body.username === "ghost") return err(404, "User 'ghost' does not exist");
    const id = `tok-${++state.tokenSeq}`;
    const now = Math.floor(Date.now() / 1000);
    const expiresIn = body.expires_in ?? state.tokenDefaultExpiry ?? 3600;
    // Self tokens (no user name, e.g. Set me up) keep the fixed value the snippets show.
    const value = body.username ? `mock-token-${id}` : "mock-token";
    state.tokenValues[id] = value;
    state.tokens.push({
      token_id: id,
      subject: body.username ?? (state.isAdmin ? "admin" : "dev"),
      description: body.description,
      scope,
      issued_at: now,
      expiry: expiresIn ? now + expiresIn : undefined,
      refreshable: body.refreshable === true,
    });
    return HttpResponse.json({
      token_id: id,
      access_token: value,
      ...(body.refreshable ? { refresh_token: `mock-refresh-${id}` } : {}),
      token_type: "Bearer",
      scope,
      ...(expiresIn ? { expires_in: expiresIn } : {}),
    });
  }),
  http.delete("*/access/api/v1/tokens/revoke", async ({ request }) => {
    const { token } = ((await request.json().catch(() => ({}))) ?? {}) as { token?: string };
    const id = Object.entries(state.tokenValues).find(([, v]) => v === token?.trim())?.[0];
    if (!id || !state.tokens.some((t) => t.token_id === id)) return err(404, "Token not found");
    state.tokens = state.tokens.filter((t) => t.token_id !== id);
    return new HttpResponse(null, { status: 200 });
  }),
  http.delete("*/access/api/v1/tokens/:id", ({ params }) => {
    if (params.id === "tok-locked") return err(403, "This token cannot be revoked");
    const before = state.tokens.length;
    state.tokens = state.tokens.filter((t) => t.token_id !== params.id);
    return before === state.tokens.length ? err(404, "Token not found") : new HttpResponse(null, { status: 200 });
  }),

  // --- /lifecycle/api/v2 ---
  // backend pending: GET /lifecycle/api/v2/release_bundle/names, /received, /groups, /records/{name}, /records/{name}/latest
  http.get("*/lifecycle/api/v2/release_bundle/names", ({ request }) => {
    if (state.brokenBundles.includes("names")) return err(500, "Release bundles unavailable");
    const project = new URL(request.url).searchParams.get("project");
    const list = state.releaseBundles.filter((b) => !project || b.project_key === project);
    return HttpResponse.json({ release_bundles: list, total: list.length });
  }),
  http.get("*/lifecycle/api/v2/release_bundle/received", ({ request }) => {
    if (state.brokenBundles.includes("received")) return err(500, "Received bundles unavailable");
    const project = new URL(request.url).searchParams.get("project");
    const list = mockReceivedBundles.filter((b) => !project || b.project_key === project);
    return HttpResponse.json({ release_bundles: list, total: list.length });
  }),
  http.get("*/lifecycle/api/v2/release_bundle/groups", ({ request }) => {
    if (state.brokenBundles.includes("groups")) return err(500, "Bundle summary unavailable");
    const project = new URL(request.url).searchParams.get("project");
    const groups = [...state.releaseBundles, ...mockReceivedBundles]
      .filter((b) => !project || b.project_key === project)
      .map((b) => {
        const versions = state.bundleVersions[b.release_bundle_name] ?? [];
        return {
          release_bundle_name: b.release_bundle_name,
          project_key: b.project_key,
          version_count: versions.length,
          stages: [...new Set(versions.flatMap((v) => (v.current_stage ? [v.current_stage] : [])))],
          statuses: [...new Set(versions.flatMap((v) => (v.status ? [v.status] : [])))],
        };
      });
    return HttpResponse.json({ release_bundles: groups });
  }),
  http.get("*/lifecycle/api/v2/release_bundle/records/:name/latest", ({ params }) => {
    const name = String(params.name);
    if (state.brokenBundles.includes(`latest:${name}`)) return err(500, "Latest version unavailable");
    const latest = state.bundleVersions[name]?.[0];
    return latest ? HttpResponse.json(latest) : err(404, `Release bundle ${name} not found`);
  }),
  // backend pending: GET/DELETE /lifecycle/api/v2/release_bundle/records/{name}/{version}, PUT/DELETE …/tag, GET statuses, signatures,
  // received/{name}/{version}/artifacts, PATCH /lifecycle/api/v2/release_bundle, GET promotion/records/{name}/{version}, POST promotion/rollback
  http.get("*/lifecycle/api/v2/release_bundle/records/:name/:version", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    const { key, record } = found;
    if (state.brokenVersion.includes(`version:${key}`)) return err(500, "Version unavailable");
    return HttpResponse.json({ ...record, ...state.bundleDetails[key] });
  }),
  http.delete("*/lifecycle/api/v2/release_bundle/records/:name/:version", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if (!state.isAdmin) return err(403, "You may not delete this release bundle version");
    const name = String(params.name);
    state.bundleVersions[name] = state.bundleVersions[name].filter((v) => v !== found.record);
    const known = state.releaseBundles.find((b) => b.release_bundle_name === name);
    if (known) known.release_bundle_version_latest = state.bundleVersions[name][0]?.release_bundle_version;
    state.versionCalls.push(`delete:${found.key}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.put("*/lifecycle/api/v2/release_bundle/records/:name/:version/tag", async ({ params, request }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    const tag = String(((await request.json()) as { tag?: string })?.tag ?? "").trim();
    if (!tag) return err(400, "A tag is required");
    if (tag.length > 128 || /\s/.test(tag)) return err(400, "Invalid tag");
    found.record.tag = tag;
    state.versionCalls.push(`tag:${found.key}:${tag}`);
    return new HttpResponse(null, { status: 200 });
  }),
  http.delete("*/lifecycle/api/v2/release_bundle/records/:name/:version/tag", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    delete found.record.tag;
    state.versionCalls.push(`untag:${found.key}`);
    return new HttpResponse(null, { status: 204 });
  }),
  // backend pending: POST/DELETE /lifecycle/api/v2/release_bundle/export/{name}/{version}, GET …/status, POST /lifecycle/api/v2/release_bundle/import
  http.post("*/lifecycle/api/v2/release_bundle/export/:name/:version", async ({ params, request }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if ((found.record.status ?? "COMPLETED").toUpperCase() !== "COMPLETED") return err(400, "Only completed versions can be exported");
    if (exportPhaseOf(state.bundleExports[found.key]) === "IN_PROGRESS") return err(409, "An export of this version is already running");
    const body = ((await request.json().catch(() => ({}))) ?? {}) as ReleaseBundleExportRequest;
    const mappings = body.modifications?.mappings ?? [];
    for (const m of mappings) {
      try {
        new RegExp(m.input);
      } catch {
        return err(400, `Invalid path mapping ${m.input}`);
      }
    }
    state.exportCalls.push(`export:${found.key}:${mappings.length}`);
    const failing = state.failingExports.includes(found.key);
    state.bundleExports[found.key] = failing
      ? { status: "FAILED", messages: [{ text: "Not enough space in the export folder" }] }
      : { status: "IN_PROGRESS", progress: 40 };
    return HttpResponse.json(state.bundleExports[found.key], { status: 202 });
  }),
  http.get("*/lifecycle/api/v2/release_bundle/export/:name/:version/status", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if (state.brokenExports.includes(found.key)) return err(500, "Export state unavailable");
    const current = state.bundleExports[found.key];
    if (!current) return err(404, `Version ${found.key} was not exported`);
    if (exportPhaseOf(current) === "IN_PROGRESS") {
      // The mock export finishes on the status call after the one that saw it running.
      state.bundleExports[found.key] = {
        status: "COMPLETED",
        exported: "2026-11-22T10:00:00.000Z",
        exported_by: "admin",
        download_url: `/artifactory/release-bundle-exports/${encodeURIComponent(String(params.name))}/${encodeURIComponent(String(params.version))}.zip`,
      };
    }
    return HttpResponse.json(current);
  }),
  http.delete("*/lifecycle/api/v2/release_bundle/export/:name/:version", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if (!state.isAdmin) return err(403, "You may not delete this export");
    if (!state.bundleExports[found.key]) return err(404, `Version ${found.key} has no export archive`);
    delete state.bundleExports[found.key];
    state.exportCalls.push(`delete-export:${found.key}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.post("*/lifecycle/api/v2/release_bundle/import", async ({ request }) => {
    if (!state.isAdmin) return err(403, "Only administrators may import release bundles");
    const bytes = new Uint8Array(await request.arrayBuffer());
    const project = new URL(request.url).searchParams.get("project");
    state.exportCalls.push(`import:${bytes.length}${project ? `:${project}` : ""}`);
    // A zip starts with "PK".
    if (bytes[0] !== 0x50 || bytes[1] !== 0x4b) return err(400, "The file is not a release bundle archive");
    return HttpResponse.json({ status: "COMPLETED", release_bundle_name: "arsenal-release", release_bundle_version: "0.9.0", messages: [{ text: "42 files imported" }] });
  }),
  http.get("*/lifecycle/api/v2/release_bundle/statuses/:name/:version", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if (state.brokenVersion.includes(`status:${found.key}`)) return err(500, "Status unavailable");
    const status = found.record.status ?? "COMPLETED";
    return HttpResponse.json({ status, messages: status === "FAILED" ? [{ text: "Build arsenal-ci number 40 was not found" }] : [] });
  }),
  http.get("*/lifecycle/api/v2/release_bundle/signatures/:name/:version", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if (state.brokenVersion.includes(`signature:${found.key}`)) return err(500, "Signature unavailable");
    return HttpResponse.json({ key_name: "release-gpg", key_type: "GPG", verified: true });
  }),
  http.get("*/lifecycle/api/v2/release_bundle/received/:name/:version/artifacts", ({ params }) => {
    const key = versionKey(String(params.name), String(params.version));
    if (state.brokenVersion.includes(`received:${key}`)) return err(500, "Received files unavailable");
    const list = mockReceivedArtifacts[key];
    return list ? HttpResponse.json({ artifacts: list, total: list.length }) : err(404, `Received version ${key} not found`);
  }),
  http.patch("*/lifecycle/api/v2/release_bundle", async ({ request }) => {
    const body = (await request.json()) as ReleaseBundlePatch;
    const found = findVersion({ name: body?.release_bundle_name, version: body?.release_bundle_version });
    if (found instanceof Response) return found;
    const detail = (state.bundleDetails[found.key] ??= {});
    const props = (detail.properties ??= {});
    const set = Object.keys(body.properties ?? {});
    if (set.some((k) => !k.trim() || /[\s=,]/.test(k))) return err(400, "Invalid property name");
    Object.assign(props, body.properties);
    for (const k of body.deleted_properties ?? []) delete props[k];
    state.versionCalls.push(`patch:${found.key}:${set.length ? `set=${set.join(",")}` : `delete=${(body.deleted_properties ?? []).join(",")}`}`);
    return new HttpResponse(null, { status: 200 });
  }),
  http.get("*/lifecycle/api/v2/promotion/records/:name/:version", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if (state.brokenVersion.includes(`promotions:${found.key}`)) return err(500, "Promotions unavailable");
    const list = state.promotions[found.key] ?? [];
    return HttpResponse.json({ promotions: list, total: list.length });
  }),
  http.post("*/lifecycle/api/v2/promotion/rollback/:name/:version", async ({ params, request }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if (!state.isAdmin) return err(403, "You may not roll back this release bundle version");
    const from = String(((await request.json()) as { from_environment?: string })?.from_environment ?? "");
    if (!from || found.record.current_stage !== from) return err(400, `Version ${found.key} is not in stage ${from || "(none)"}`);
    const list = (state.promotions[found.key] ??= []);
    const previous = [...list].reverse().find((p) => p.environment === from && (p.type ?? "PROMOTION") === "PROMOTION")?.source_environment;
    if (previous) found.record.current_stage = previous;
    else delete found.record.current_stage;
    list.push({ environment: previous, source_environment: from, status: "COMPLETED", created: new Date().toISOString(), created_by: "admin", type: "ROLLBACK" });
    state.versionCalls.push(`rollback:${found.key}:${from}`);
    return new HttpResponse(null, { status: 200 });
  }),
  http.get("*/lifecycle/api/v2/release_bundle/records/:name", ({ params }) => {
    const name = String(params.name);
    if (state.brokenBundles.includes(`records:${name}`)) return err(500, "Versions unavailable");
    const versions = state.bundleVersions[name];
    if (!versions) return err(404, `Release bundle ${name} not found`);
    return HttpResponse.json({ release_bundles: versions, total: versions.length });
  }),
  // backend pending: POST /lifecycle/api/v2/release_bundle
  http.post("*/lifecycle/api/v2/release_bundle", async ({ request }) => {
    const url = new URL(request.url);
    const project = url.searchParams.get("project") ?? undefined;
    const body = (await request.json()) as ReleaseBundleCreateRequest;
    const name = body?.release_bundle_name?.trim();
    const version = body?.release_bundle_version?.trim();
    if (!name || !version) return err(400, "Release bundle name and version are required");
    if (state.bundleVersions[name]?.some((v) => v.release_bundle_version === version)) {
      return err(409, `Release bundle ${name} version ${version} already exists`);
    }
    const key = request.headers.get("X-JFrog-Signing-Key-Name");
    if (key && !state.keyPairs.some((k) => k.pairName === key)) return err(400, `Signing key ${key} was not found`);
    const src = body.source ?? {};
    if (body.source_type === "builds") {
      const missing = (src.builds ?? []).find((b) => !findBuild(b.build_name, project)?.runs.some((r) => r.number === b.build_number));
      if (!src.builds?.length) return err(400, "No builds were given");
      if (missing) return err(404, `Build ${missing.build_name} number ${missing.build_number} was not found`);
    } else if (body.source_type === "release_bundles") {
      if (!src.release_bundles?.length) return err(400, "No release bundles were given");
    } else if (body.source_type === "artifacts") {
      if (!src.artifacts?.length) return err(400, "No artifacts were given");
    } else if (body.source_type === "aql") {
      if (!src.aql?.trim().startsWith("items.find")) return err(400, "The AQL query must be an items.find query");
    } else return err(400, `Unknown source type ${String(body.source_type)}`);
    state.lastBundleRequest = body;
    state.bundleCalls.push(`create:${name}/${version}:${body.source_type}${project ? `:${project}` : ""}${key ? `:key=${key}` : ""}`);
    const created = new Date().toISOString();
    const repository = project && project !== "default" ? `${project}-release-bundles-v2` : "release-bundles-v2";
    state.bundleVersions[name] = [
      { release_bundle_name: name, release_bundle_version: version, status: "PROCESSING", created, created_by: "admin", repository_key: repository, project_key: project },
      ...(state.bundleVersions[name] ?? []),
    ];
    const known = state.releaseBundles.find((b) => b.release_bundle_name === name);
    if (known) known.release_bundle_version_latest = version;
    else state.releaseBundles.push({ release_bundle_name: name, project_key: project ?? "default", repository_key: repository, release_bundle_version_latest: version });
    return HttpResponse.json({ repository_key: repository, release_bundle_name: name, release_bundle_version: version, created }, { status: 202 });
  }),
  // backend pending: GET /lifecycle/api/v2/promotion/records/{name}, POST /lifecycle/api/v2/promotion/records/{name}/{version},
  // GET /lifecycle/api/v2/promotion/statuses/{name}/{version}/{id}, GET /access/api/v2/lifecycle (task 8.4)
  http.get("*/lifecycle/api/v2/promotion/records/:name", ({ params }) => {
    const name = String(params.name);
    if (state.brokenStages.includes(`promotions:${name}`)) return err(500, "Promotions unavailable");
    const list = Object.entries(state.promotions)
      .filter(([k]) => k.startsWith(`${name}/`))
      .flatMap(([k, ps]) => ps.map((p) => ({ release_bundle_name: name, release_bundle_version: k.slice(name.length + 1), ...p })));
    return HttpResponse.json({ promotions: list, total: list.length });
  }),
  http.post("*/lifecycle/api/v2/promotion/records/:name/:version", async ({ params, request }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    if (!state.isAdmin) return err(403, "You may not promote this release bundle version");
    const url = new URL(request.url);
    const project = url.searchParams.get("project") ?? "";
    const operation = url.searchParams.get("operation") ?? "copy";
    if (!["copy", "move"].includes(operation)) return err(400, `Unknown operation ${operation}`);
    const body = (await request.json()) as PromotionRequest;
    const env = String(body?.environment ?? "");
    const stages = state.lifecycles[project] ?? state.lifecycles[""];
    if (!stages.includes(env)) return err(400, `Stage ${env || "(none)"} is not in the lifecycle`);
    if ((found.record.status ?? "COMPLETED") !== "COMPLETED") return err(409, `Version ${found.key} is not completed`);
    if (found.record.current_stage === env) return err(409, `Version ${found.key} is already in ${env}`);
    const overlap = (body.included_repository_keys ?? []).filter((k) => (body.excluded_repository_keys ?? []).includes(k));
    if (overlap.length) return err(400, `Repositories both included and excluded: ${overlap.join(", ")}`);
    const key = request.headers.get("X-JFrog-Signing-Key-Name");
    if (key && !state.keyPairs.some((k) => k.pairName === key)) return err(400, `Signing key ${key} was not found`);
    const created = new Date();
    const millis = created.getTime() + Object.keys(state.promotionStatuses).length;
    const failing = state.promotionGateFails;
    const evaluations = [
      { name: "release-approved", decision: failing === "release-approved" ? "FAIL" : "PASS", message: failing === "release-approved" ? "No approval was recorded" : undefined },
      { name: "no-critical-findings", decision: failing === "no-critical-findings" ? "FAIL" : "PASS" },
    ];
    const status = failing ? "FAILED" : "COMPLETED";
    const source = found.record.current_stage;
    state.promotionStatuses[String(millis)] = { status, environment: env, evaluations, messages: failing ? [{ text: `Gate ${failing} failed` }] : [] };
    (state.promotions[found.key] ??= []).push({
      environment: env,
      source_environment: source,
      status,
      created: created.toISOString(),
      created_millis: millis,
      created_by: "admin",
      type: "PROMOTION",
      evaluations,
    });
    if (!failing) found.record.current_stage = env;
    state.versionCalls.push(`promote:${found.key}:${env}:${operation}${body.overwrite_existing_artifacts ? ":overwrite" : ""}${key ? `:key=${key}` : ""}${body.included_repository_keys?.length ? `:include=${body.included_repository_keys.join(",")}` : ""}${body.excluded_repository_keys?.length ? `:exclude=${body.excluded_repository_keys.join(",")}` : ""}`);
    return HttpResponse.json(
      { release_bundle_name: String(params.name), release_bundle_version: String(params.version), environment: env, created: created.toISOString(), created_millis: millis },
      { status: 202 },
    );
  }),
  http.get("*/lifecycle/api/v2/promotion/statuses/:name/:version/:id", ({ params }) => {
    const found = findVersion(params);
    if (found instanceof Response) return found;
    const status = state.promotionStatuses[String(params.id)];
    return status ? HttpResponse.json(status) : err(404, `Promotion ${String(params.id)} not found`);
  }),
  http.get("*/access/api/v2/lifecycle", ({ request }) => {
    if (state.brokenStages.includes("lifecycle")) return err(500, "Lifecycle unavailable");
    const project = new URL(request.url).searchParams.get("project") ?? "";
    const stages = state.lifecycles[project] ?? state.lifecycles[""];
    const answer: LifecycleAnswer = {
      categories: [
        { category: "code", stages: [{ name: "PR", scope: "global" }] },
        { category: "promote", stages: stages.map((name) => ({ name, scope: name.startsWith(`${project}-`) && project ? "project" : "global" })) },
      ],
    };
    return HttpResponse.json(answer);
  }),

  // backend pending: PATCH /access/api/v2/lifecycle, GET/POST /access/api/v2/stages, GET/PATCH/DELETE /access/api/v2/stages/{name} (task 8.6)
  http.patch("*/access/api/v2/lifecycle", async ({ request }) => {
    if (state.brokenStages.includes("patch-lifecycle")) return err(500, "Lifecycle could not be saved");
    const project = new URL(request.url).searchParams.get("project") ?? "";
    const body = (await request.json()) as { promote_stages?: unknown };
    const names = Array.isArray(body.promote_stages) ? body.promote_stages.map(String) : [];
    const known = (n: string) => state.stages.find((s) => s.name === n && (s.scope !== "project" || (project && s.project_key === project)));
    const unknown = names.find((n) => !known(n));
    if (unknown) return err(400, `Stage ${unknown} does not exist in this scope`);
    if (names.includes("PROD")) return err(400, "PROD is the release stage and is always last");
    if (new Set(names).size !== names.length) return err(400, "A stage can be in the lifecycle once");
    state.lifecycles[project] = [...names, "PROD"];
    state.stageCalls.push(`lifecycle:${project || "global"}:${names.join(",")}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.get("*/access/api/v2/stages", ({ request }) => {
    if (state.brokenStages.includes("stages")) return err(500, "Stages unavailable");
    const project = new URL(request.url).searchParams.get("project");
    const lifecycleNames = (n: string) => Object.entries(state.lifecycles).filter(([, l]) => l.includes(n)).map(([k]) => k || "global");
    return HttpResponse.json(
      state.stages
        .filter((s) => s.scope !== "project" || (project && s.project_key === project))
        .map((s) => ({ ...s, used_in_lifecycles: lifecycleNames(s.name) })),
    );
  }),
  http.post("*/access/api/v2/stages", async ({ request }) => {
    const body = (await request.json()) as Stage;
    const name = String(body.name ?? "");
    if (state.stages.some((s) => s.name.toLowerCase() === name.toLowerCase())) return err(409, `Stage ${name} already exists`);
    if (body.scope === "project" && !name.startsWith(`${body.project_key ?? ""}-`)) return err(400, `A stage of project ${body.project_key ?? ""} starts with ${body.project_key ?? ""}-`);
    state.stages.push({ name, scope: body.scope, project_key: body.project_key, category: body.category, repositories: body.repositories ?? [] });
    state.stageCalls.push(`post:${body.scope === "project" ? body.project_key : "global"}:${name}:${body.category}`);
    return new HttpResponse(null, { status: 201 });
  }),
  http.get("*/access/api/v2/stages/:name", ({ params }) => {
    const name = String(params.name);
    if (state.brokenStages.includes(`stage:${name}`)) return err(500, "Stage unavailable");
    const stage = state.stages.find((s) => s.name === name);
    return stage ? HttpResponse.json(stage) : err(404, `Stage ${name} not found`);
  }),
  http.patch("*/access/api/v2/stages/:name", async ({ params, request }) => {
    const name = String(params.name);
    const stage = state.stages.find((s) => s.name === name);
    if (!stage) return err(404, `Stage ${name} not found`);
    const body = (await request.json()) as { repositories?: string[] };
    const missing = (body.repositories ?? []).find((k) => !state.repos.some((r) => r.key === k));
    if (missing) return err(400, `Repository ${missing} does not exist`);
    stage.repositories = body.repositories ?? [];
    state.stageCalls.push(`patch:${name}:${stage.repositories.join(",")}`);
    return HttpResponse.json(stage);
  }),
  http.delete("*/access/api/v2/stages/:name", ({ params }) => {
    const name = String(params.name);
    if (name === "PROD") return err(400, "PROD is the release stage and cannot be deleted");
    const index = state.stages.findIndex((s) => s.name === name);
    if (index < 0) return err(404, `Stage ${name} not found`);
    const used = Object.entries(state.lifecycles).find(([, l]) => l.includes(name));
    if (used) return err(409, `Stage ${name} is in the lifecycle of ${used[0] || "the global scope"}; detach it first`);
    state.stages.splice(index, 1);
    state.stageCalls.push(`delete:${name}`);
    return new HttpResponse(null, { status: 204 });
  }),

  // backend pending: GET /artifactory/{repo}/{path} (stored files; registered last so every /artifactory/api handler wins)
  // Keys and certificates (task 9.4), system logs and support bundles (task 9.6): before the native content catch-alls below.
  ...keyHandlers(state),
  ...logHandlers(() => state.isAdmin),
  // Service status and storage monitoring (task 9.7). backend pending: readiness, router health, storageinfo/calculate.
  ...monitoringHandlers(() => state.isAdmin),
  ...transfersHandlers(() => state.isAdmin),
  // Maintenance, backups and system import/export (task 9.8). backend pending: storage gc/optimize/prune, export/import system.
  ...maintenanceHandlers(
    () => state.isAdmin,
    (t) => void state.tasks.push(t),
  ),
  // Cleanup policies (task 9.9). backend pending: every /artifactory/api/cleanup/* call.
  ...cleanupHandlers(() => state.isAdmin),
  http.get("*/artifactory/*", ({ request }) => {
    const rest = decodeURIComponent(new URL(request.url).pathname.replace(/^.*\/artifactory\//, ""));
    if (rest.startsWith("api/")) return err(404, "Not found");
    const body = state.content[rest];
    if (typeof body === "string") return HttpResponse.text(body);
    return body === undefined ? err(404, "Could not find resource") : HttpResponse.json(body);
  }),

  // backend pending: DELETE /artifactory/{repo}/{path} (a folder with everything under it)
  http.delete("*/artifactory/*", ({ request }) => {
    const rest = decodeURIComponent(new URL(request.url).pathname.replace(/^.*\/artifactory\//, ""));
    if (rest.startsWith("api/")) return err(404, "Not found");
    const [repo = "", ...segs] = rest.split("/");
    const key = storageKey(repo, segs.join("/"));
    if (key.endsWith("/")) return err(400, "Cannot delete a repository root");
    if (!state.storage[key]) return err(404, "Could not find resource");
    const cls = state.repos.find((r) => r.key === repo)?.rclass;
    if (state.trashEnabled && (cls === "local" || cls === "federated")) toTrash(repo, key);
    removeTree(key);
    return new HttpResponse(null, { status: 204 });
  }),

  // backend pending: PUT /artifactory/{repo}/{path}[;k=v...] (deploy, checksum deploy, X-Explode-Archive)
  http.put("*/artifactory/*", async ({ request }) => {
    const rawRest = new URL(request.url).pathname.replace(/^.*\/artifactory\//, "");
    if (rawRest.startsWith("api/")) return err(404, "Not found");
    const [rawPath, ...matrix] = rawRest.split(";");
    const [repo = "", ...segs] = decodeURIComponent(rawPath).split("/");
    const target = state.repos.find((r) => r.key === repo);
    if (!target) return err(404, `Repository ${repo} does not exist`);
    if (target.rclass !== "local" && target.rclass !== "federated") return err(403, `Repository ${repo} does not accept deployments`);
    const path = segs.filter(Boolean).join("/");
    if (!path) return err(400, "A deploy needs a file path");
    const props: Record<string, string[]> = {};
    for (const m of matrix.filter(Boolean)) {
      const [k = "", v = ""] = m.split("=");
      props[decodeURIComponent(k)] = v.split(",").map(decodeURIComponent);
    }
    const sha1 = request.headers.get("X-Checksum-Sha1") ?? undefined;
    const sha256 = request.headers.get("X-Checksum-Sha256") ?? undefined;
    if (request.headers.get("X-Checksum-Deploy") === "true") {
      const held = Object.values(state.storage).find((i) => sha1 && i.checksums?.sha1 === sha1);
      if (!held) return err(404, `Checksum deploy failed: no content with SHA-1 ${sha1}`);
      return HttpResponse.json(storeFile(repo, path, Number(held.size ?? 0), held.checksums ?? {}, props), { status: 201 });
    }
    const body = new Uint8Array(await request.arrayBuffer());
    if (request.headers.get("X-Explode-Archive") === "true") {
      const folder = path.split("/").slice(0, -1).join("/");
      const entries = zipEntries(body);
      if (!entries) return err(400, "The archive is not a zip file");
      for (const e of entries) storeFile(repo, [folder, e.name].filter(Boolean).join("/"), e.size, {}, props);
      return new HttpResponse(null, { status: 200 });
    }
    const actual = { sha1: await hex("SHA-1", body), sha256: await hex("SHA-256", body), md5: "0".repeat(32) };
    if ((sha1 && sha1 !== actual.sha1) || (sha256 && sha256 !== actual.sha256))
      return err(409, "Checksum mismatch: the content does not match the checksum sent");
    return HttpResponse.json(storeFile(repo, path, body.length, actual, props, { sha1, sha256 }), { status: 201 });
  }),

  // --- /access/api/v2/permissions (task 5.3) ---
  // backend pending: every permission call below (msw only)
  http.get("*/access/api/v2/permissions", ({ request }) => {
    if (!state.permissionsServed) return err(404, "Not found");
    if (!state.isAdmin) return err(403, "Forbidden");
    const start = Number(new URL(request.url).searchParams.get("cursor") ?? 0);
    const next = start + state.permissionsPageSize;
    return HttpResponse.json({
      permissions: state.permissions.slice(start, next).map((p) => ({ name: p.name, uri: `/access/api/v2/permissions/${p.name}` })),
      ...(next < state.permissions.length ? { cursor: String(next) } : {}),
    });
  }),
  http.post("*/access/api/v2/permissions", async ({ request }) => {
    const body = (await request.json()) as AccessPermission;
    if (!body.name) return err(400, "name is required");
    if (state.permissions.some((p) => p.name === body.name)) return err(409, `Permission '${body.name}' already exists`);
    const problem = permissionProblem(body.resources ?? {});
    if (problem) return err(400, problem);
    state.permissions.push(body);
    state.permissionCalls.push(`post:${body.name}`);
    return HttpResponse.json(body, { status: 201 });
  }),
  http.get("*/access/api/v2/permissions/:name", ({ params }) => {
    if (state.brokenPermissions.includes(params.name as string)) return err(500, "Permission store unavailable");
    const p = state.permissions.find((x) => x.name === params.name);
    return p ? HttpResponse.json(p) : err(404, `Permission '${String(params.name)}' not found`);
  }),
  http.put("*/access/api/v2/permissions/:name/:type", async ({ params, request }) => {
    const p = state.permissions.find((x) => x.name === params.name);
    if (!p) return err(404, `Permission '${String(params.name)}' not found`);
    const type = params.type as keyof NonNullable<AccessPermission["resources"]>;
    const body = (await request.json()) as NonNullable<AccessPermission["resources"]>[typeof type];
    const problem = permissionProblem({ [type]: body });
    if (problem) return err(400, problem);
    p.resources = { ...p.resources, [type]: body };
    state.permissionCalls.push(`put:${p.name}:${type}`);
    return new HttpResponse(null, { status: 200 });
  }),
  http.delete("*/access/api/v2/permissions/:name/:type", ({ params }) => {
    const p = state.permissions.find((x) => x.name === params.name);
    const type = params.type as keyof NonNullable<AccessPermission["resources"]>;
    if (!p?.resources?.[type]) return err(404, "Not found");
    delete p.resources[type];
    state.permissionCalls.push(`delete:${p.name}:${type}`);
    return new HttpResponse(null, { status: 204 });
  }),
  http.delete("*/access/api/v2/permissions/:name", ({ params }) => {
    if (params.name === "readers") return err(409, "Permission 'readers' is protected and cannot be deleted");
    const before = state.permissions.length;
    state.permissions = state.permissions.filter((x) => x.name !== params.name);
    if (state.permissions.length === before) return err(404, `Permission '${String(params.name)}' not found`);
    state.permissionCalls.push(`delete:${String(params.name)}`);
    return new HttpResponse(null, { status: 204 });
  }),

  ...evidenceHandlers,
  ...webhookHandlers(() => state.isAdmin),
  ...hubHandlers,

  // Platform shell probes: not served by Arsenal.
  http.get("*/session", () => new HttpResponse(null, { status: 404 })),
  http.get("*/embed/shell/v1/context", () => new HttpResponse(null, { status: 404 })),
];
