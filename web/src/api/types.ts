/** Types for the public REST compatibility surface. */

export type RepoClass = "local" | "remote" | "virtual" | "federated";

/** `GET /artifactory/api/repositories` list entry (REQ-REPOS-019). */
export type RepositorySummary = {
  key: string;
  type: "LOCAL" | "REMOTE" | "VIRTUAL" | "FEDERATED" | string;
  description?: string;
  url?: string;
  packageType: string;
};

/** Repository config document (REQ-REPOS-001..003). Unknown fields are kept. */
export type RepositoryConfig = {
  key: string;
  rclass: RepoClass;
  packageType: string;
  description?: string;
  notes?: string;
  includesPattern?: string;
  excludesPattern?: string;
  url?: string;
  repositories?: string[];
  defaultDeploymentRepo?: string;
  /** Project the repository is assigned to. */
  projectKey?: string;
  /** Remote: do not reach the upstream, serve the cache only (REQ-REPOS-032). */
  offline?: boolean;
  /** Resolution off: the repository serves and accepts nothing (REQ-REPOS-038). */
  blackedOut?: boolean;
  /** Federated: the members it syncs with; a member with `enabled: false` has its sync paused. */
  members?: FederationMember[];
  /**
   * Federated: base URL of the site that defines the federation. When it is
   * another site, this site is a member and its federation controls are hidden.
   */
  federationOwner?: string;
  /** Replication targets, when the config document lists them (managed in task 3.7). */
  replications?: ReplicationConfig[];
  [extra: string]: unknown;
};

/** `GET /artifactory/api/repositories/existence?repoKey=` (REQ-REPOS-046). */
export type RepositoryExistence = { exists: boolean; matchingRepoTypes?: string[]; projectKey?: string };

/**
 * A member of a federated repository: `<base>/artifactory/<key>` of a site.
 * `enabled: false` pauses the sync with it; a receiving-only member gets
 * changes but sends none.
 */
export type FederationMember = { url: string; enabled?: boolean; receivingOnly?: boolean };

/** One mirror (member) row of `GET /artifactory/api/v2/federation/status/repo/{key}`. */
export type FederationMirrorStatus = {
  url: string;
  /** HEALTHY, LAGGING, FAILING, PAUSED, … */
  status: string;
  /** How far the mirror is behind, in milliseconds. */
  lagMs?: number;
  lastEventTime?: string;
  binaryTasksInProgress?: number;
  binaryTasksFailed?: number;
};

/** `GET /artifactory/api/v2/federation/status/repo/{key}`: the federation status of one repository. */
export type FederationRepoStatus = {
  repoKey: string;
  /** Artifacts held with their binaries. */
  fullyReplicatedCount?: number;
  /** Artifacts whose metadata arrived but whose binary is still to be fetched. */
  metadataOnlyCount?: number;
  binaryTasksInProgress?: number;
  binaryTasksFailed?: number;
  mirrors?: FederationMirrorStatus[];
};

/** `GET /artifactory/api/federation/status/stateSummary`: federated repositories per state. */
export type FederationStateSummary = { inSync?: number; lagging?: number; failing?: number; paused?: number; total?: number };

export type FederationPriority = "STANDARD" | "HIGH";

/** One row of `GET /artifactory/api/federation/status/stateList`. */
export type FederationRepoState = {
  repoKey: string;
  packageType?: string;
  /** HEALTHY, LAGGING, FAILING, PAUSED, … */
  status: string;
  /** Lag of the slowest member, in milliseconds. */
  lagMs?: number;
  memberCount?: number;
  lastEventTime?: string;
  priority?: FederationPriority | string;
  projectKey?: string;
};

/** One entry of `GET /artifactory/api/federation/status/mirrorsLag` (most lagging first). */
export type FederationMirrorLag = { repoKey: string; url: string; lagMs: number };

/** One entry of `GET /artifactory/api/federation/status/unavailableMirrors`. */
export type FederationUnavailableMirror = { repoKey: string; url: string; since?: string; reason?: string };

/** One member of `GET /artifactory/api/federation/status/connectionStates/{key}`. */
export type FederationMemberState = { url: string; worstOutgoingStatus: string };

/** One metadata event connection (source → target) of a federated repository. */
export type FederationConnection = {
  id: string;
  source: string;
  target: string;
  status: string;
  latencyMs?: number;
  queuedEvents?: number;
  lastEventTime?: string;
  error?: string;
};

/** `GET /artifactory/api/federation/status/connectionStates/{key}`. */
export type FederationConnectionStates = { repoKey: string; members?: FederationMemberState[]; connections?: FederationConnection[] };

/** `GET /artifactory/api/federation/status/repo/{key}`: binary tasks and metadata status of one repository. */
export type FederationRepoMonitor = {
  repoKey: string;
  binaryTasksInProgress?: number;
  binaryTasksFailed?: number;
  /** State of the metadata events (HEALTHY, LAGGING, …). */
  metadataStatus?: string;
  lastEventTime?: string;
};

/** One entry of `GET /artifactory/api/federation/binaries/failures/list?repoKey=`. */
export type FederationBinaryFailure = {
  id: string;
  path: string;
  memberUrl: string;
  error?: string;
  failedAt?: string;
  attempts?: number;
};

/** One remote deployment of `GET /artifactory/api/federation/state` (the per-deployment view). */
export type FederationDeploymentState = {
  url: string;
  status: string;
  binariesToFetch?: number;
  fetchFailures?: number;
  mostDelayedLagMs?: number;
};

/** `GET /artifactory/api/repositories/configurations` (REQ-REPOS-022): full configs keyed by class. */
export type RepositoryConfigurations = Partial<Record<"LOCAL" | "REMOTE" | "VIRTUAL" | "FEDERATED" | string, RepositoryConfig[]>>;

/** `GET /artifactory/api/v3/repositories` entry: class plus a federated flag and the last activity. */
export type RepositoryV3 = {
  key: string;
  rclass: RepoClass | string;
  packageType: string;
  federated?: boolean;
  /** Last download, deploy or config change (ISO). */
  lastActivity?: string;
};

/** One report of `DELETE /artifactory/api/v2/repositories/batch` (REQ-REPOS-043, REQ-REPOS-016). */
export type RepoDeleteReport = { repoKey: string; statusMsg?: string; deletedArtifactsCount?: number; success: boolean };

export type RepositoryListFilter = {
  type?: "local" | "remote" | "virtual" | "federated";
  packageType?: string;
  /** Project key: only repositories assigned to that project. */
  project?: string;
  limit?: number;
  offset?: number;
};

export type Page<T> = { items: T[]; total?: number; offset?: number; limit?: number };

/** `GET /artifactory/api/storage/<repo>/<path>` (REQ-REPOS-028). */
export type StorageChild = { uri: string; folder: boolean };
export type StorageItem = {
  repo: string;
  path: string;
  created?: string;
  createdBy?: string;
  lastModified?: string;
  lastUpdated?: string;
  modifiedBy?: string;
  downloadUri?: string;
  mimeType?: string;
  size?: string;
  checksums?: Checksums;
  /** Checksums the client sent on deploy; a difference is a checksum mismatch. */
  originalChecksums?: Checksums;
  children?: StorageChild[];
  uri?: string;
};

export type Checksums = { sha1?: string; md5?: string; sha256?: string };

/** `GET /artifactory/api/storage/<repo>/<path>?stats`. */
/** Properties of an item: each key has one or more values. */
export type ItemProperties = Record<string, string[]>;

export type StorageStats = {
  uri?: string;
  downloadCount?: number;
  lastDownloaded?: number;
  lastDownloadedBy?: string;
  remoteDownloadCount?: number;
  remoteLastDownloaded?: number;
};

/**
 * `GET /artifactory/api/v2/security/permissions/{users|groups}/<name>`
 * (REQ-SECURITY-025): the targets that grant the principal something, each
 * section with that principal's actions as a flat list.
 */
export type PermissionSection = {
  actions: string[];
  repositories?: string[];
  "include-patterns"?: string[];
  "exclude-patterns"?: string[];
};
export type PrincipalPermission = { name: string; repo?: PermissionSection; build?: PermissionSection };

/** `POST /artifactory/api/search/buildArtifacts`. */
export type BuildArtifactsQuery = { buildName: string; buildNumber: string; repos?: string[]; mappings?: unknown[] };
export type BuildArtifactsResult = { results: { downloadUri: string }[] };

/** `POST /artifactory/api/copy|move/...` answer (REQ-CLI-026..029). */
export type CopyMoveMessage = { level?: string; message?: string };
export type CopyMoveResult = { messages: CopyMoveMessage[] };

/** `GET /artifactory/api/storage/<repo>/<path>?list&deep=0` (file list). */
export type FileListEntry = { uri: string; size?: number; lastModified?: string; folder: boolean; sha1?: string };
export type FileList = { uri?: string; created?: string; files: FileListEntry[] };

/** `GET /artifactory/api/security/users` entry. */
export type UserSummary = { name: string; uri?: string; realm?: string };

/** `GET /access/api/v1/tokens` (REQ-SECURITY-039). */
export type AccessToken = {
  token_id: string;
  subject: string;
  expiry?: number;
  issued_at?: number;
  refreshable?: boolean;
  description?: string;
  scope?: string;
  /** Epoch seconds of the last use, when the server tracks it. */
  last_used?: number;
};

/** `POST /access/api/v1/tokens` request / response (REQ-SECURITY-034). */
export type CreateTokenRequest = {
  description?: string;
  /** Seconds; `0` = never expires (admins only). */
  expires_in?: number;
  scope?: string;
  refreshable?: boolean;
  username?: string;
  audience?: string;
  project_key?: string;
};

/** `GET /access/api/v1/config/token/default_expiry`: seconds, `0` = never. */
export type TokenDefaultExpiry = { default_expiry: number };
export type CreateTokenResponse = {
  token_id: string;
  access_token: string;
  refresh_token?: string;
  expires_in?: number;
  scope?: string;
  token_type?: string;
};

/** `GET /artifactory/api/system/version`. */
export type SystemVersion = {
  version: string;
  revision?: string;
  addons?: string[];
  license?: string;
  /** Server that answered (`ARSENAL_INSTANCE_NAME`, else its host name). */
  instanceName?: string;
};

/** `/lifecycle/api/v2/promotion/records/{name}` entries. */
export type PromotionRecord = {
  release_bundle_name?: string;
  release_bundle_version?: string;
  environment?: string;
  status?: string;
  created?: string;
  created_millis?: number;
  created_by?: string;
  /** Stage the version was in before (assumed field name). */
  source_environment?: string;
  /** PROMOTION (default) or ROLLBACK (assumed). */
  type?: string;
  comment?: string;
  /** Gate results of the promotion (assumed shape). */
  evaluations?: PromotionEvaluation[];
  /** Evidence written for this promotion (assumed). */
  evidence_id?: string;
  messages?: { text?: string; message?: string }[];
  [extra: string]: unknown;
};
/** One gate result of a promotion (assumed shape). */
export type PromotionEvaluation = { name: string; decision?: string; message?: string };
export type PromotionRecords = { promotions: PromotionRecord[]; total?: number };

/** Native session (fork's own `/api/v1/auth/*`). */
export type LoginRequest = { username: string; password: string };
export type LoginResponse = {
  access_token: string;
  refresh_token: string;
  expires_in: number;
  token_type: string;
  must_change_password: boolean;
  totp_required?: boolean;
  totp_enrollment_required?: boolean;
  totp_token?: string;
  backup_codes?: string[];
};
export type SsoProviderInfo = {
  id: string;
  name: string;
  provider_type: "oidc" | "saml" | "ldap" | string;
  login_url: string;
};
/**
 * How `/login` offers SSO (`ui.login_page` of `GET /api/v1/system/config`):
 * `form` shows the SSO buttons and the local form, `sso` only the buttons and
 * `sso_redirect` goes straight to the provider. `/login?local` always shows
 * the full page.
 */
export type LoginMode = "form" | "sso" | "sso_redirect";
export type LoginPageSettings = { mode: LoginMode; sso_provider: string | null };
export type TotpSetupResponse = {
  secret: string;
  qr_code_url: string;
};
export type TotpEnableResponse = {
  backup_codes: string[];
};
export type CurrentUser = {
  runtime?: "indentiadb";
  id: string;
  username: string;
  email: string;
  display_name?: string | null;
  is_admin: boolean;
  totp_enabled: boolean;
};

/** `GET /artifactory/api/security/configuration/passwordExpirationPolicy` (task 5.5). */
export type PasswordExpirationPolicy = { enabled?: boolean; passwordMaxAge?: number; notifyByEmail?: boolean };

/** `GET/PATCH /access/api/v1/config/security/password_policy` (task 5.7): minimum length and minimum count per character class. */
export type PasswordPolicy = { length?: number; uppercase?: number; lowercase?: number; digit?: number; special_char?: number };

/** `GET /access/api/v1/config/security/user_lock_policy` (task 5.7). */
export type AccessUserLockPolicy = { enabled?: boolean; max_login_attempts?: number; attempts?: number; loginAttempts?: number };

/** `GET /artifactory/api/security/userLockPolicy` (task 5.7). */
export type ClassicUserLockPolicy = { enabled?: boolean; loginAttempts?: number };

/** `POST /artifactory/api/security/users/authorization/changePassword` body (task 5.5). */
export type ChangePasswordRequest = { userName: string; oldPassword: string; newPassword1: string; newPassword2: string };

/** `GET /access/api/v1/projects` entry. */
export type Project = {
  project_key: string;
  display_name?: string;
  description?: string;
  /** What the project's admins may do (task 6.1). */
  admin_privileges?: ProjectAdminPrivileges;
  /** Storage quota in bytes; absent, `0` or `-1` = no quota. */
  storage_quota_bytes?: number;
  [extra: string]: unknown;
};

export type ProjectAdminPrivileges = { manage_members?: boolean; manage_resources?: boolean; index_resources?: boolean };

/** `POST /access/api/v1/projects` body; `PUT /access/api/v1/projects/{key}` sends only the changed fields. */
export type ProjectBody = {
  project_key?: string;
  display_name?: string;
  description?: string;
  admin_privileges?: ProjectAdminPrivileges;
  storage_quota_bytes?: number;
};

/** Member kinds of a project (task 6.2): the path segment of `/access/api/v1/projects/{key}/<kind>`. */
export type ProjectMemberKind = "users" | "groups";

/** A user or group of a project with its project roles (task 6.2). */
export type ProjectMember = { name: string; roles?: string[] };

/** `GET /access/api/v1/projects/{key}/users` and `/groups`: `{members: [...]}` or a bare list. */
export type ProjectMemberList = { members?: ProjectMember[] } | ProjectMember[];

/** `GET /access/api/v1/projects/_/repositories/{repo}`: the project a repository is assigned to. */
export type RepositoryProject = { project_key?: string; projectKey?: string; [extra: string]: unknown };

/**
 * `GET /artifactory/api/admin/projects/{key}/connectableRepos` entry (task 6.3):
 * a repository shared into the project. Read tolerantly, names vary by version.
 */
export type ConnectableRepo = {
  repoKey?: string;
  key?: string;
  repoType?: string;
  rclass?: string;
  type?: string;
  packageType?: string;
  /** Project that owns the repository. */
  sourceProjectKey?: string;
  projectKey?: string;
  project_key?: string;
  sharedDate?: string | number;
  sharedAt?: string | number;
  shared_date?: string | number;
  readOnly?: boolean;
  read_only?: boolean;
  /** `READ` or `READ_ANNOTATE` (or a list of actions). */
  permission?: string;
  permissions?: string[];
  /** A remote that points at a repository of this same instance. */
  internalRemote?: boolean;
  internal_remote?: boolean;
  [extra: string]: unknown;
};
export type ConnectableReposAnswer = ConnectableRepo[] | { repositories?: ConnectableRepo[]; repos?: ConnectableRepo[] };

/** `GET /artifactory/api/admin/repositories/{repo}/projectScopedConsumers` entry (task 6.3): a project the repository is shared with. */
export type ProjectScopedConsumer =
  | string
  | { projectKey?: string; project_key?: string; key?: string; readOnly?: boolean; read_only?: boolean; permission?: string; sharedDate?: string | number; [extra: string]: unknown };
export type ProjectScopedConsumersAnswer = ProjectScopedConsumer[] | { consumers?: ProjectScopedConsumer[]; projects?: ProjectScopedConsumer[] };

/** `repositoriesSummaryList` entry of `GET /artifactory/api/storageinfo`. */
export type StorageRepositorySummary = {
  repoKey: string;
  repoType?: string;
  packageType?: string;
  /** Human size such as "1.2 MB". */
  usedSpace?: string;
  usedSpaceInBytes?: number;
  filesCount?: number;
  foldersCount?: number;
  itemsCount?: number;
  /** Share of all used space, such as "12.5%". */
  percentage?: string;
  [extra: string]: unknown;
};

/** `GET /artifactory/api/storageinfo` (only the fields the overview reads). */
export type StorageInfo = {
  computedAt?: string;
  binariesSummary?: {
    binariesCount?: string;
    binariesSize?: string;
    artifactsSize?: string;
    artifactsCount?: string;
    itemsCount?: string;
    /** Space saved by storing each binary once, such as "66.67%". */
    optimization?: string;
  };
  fileStoreSummary?: { storageType?: string; totalSpace?: string; usedSpace?: string; freeSpace?: string };
  repositoriesSummaryList?: StorageRepositorySummary[];
  [extra: string]: unknown;
};

/** One folder (or repository root) of `GET /artifactory/api/v1/storage/tree`. */
export type StorageTreeNode = {
  name: string;
  files: number;
  /** Sum of the sizes of the files below this folder. */
  bytes: number;
  /** Bytes of the distinct objects stored below this folder: a file stored under several paths counts once. */
  stored: number;
  /** Latest change of a file below this folder. */
  modified?: string;
  children?: StorageTreeNode[];
  /** Children the limit left out. */
  more?: number;
};

/** `GET /artifactory/api/v1/storage/tree`: the server's cached rollup, one root node per repository. */
export type StorageTree = {
  computedAt: string;
  /** Seconds since the rollup was built. */
  ageSeconds: number;
  /** A newer rollup is being built; ask again shortly. */
  refreshing: boolean;
  elapsedMs: number;
  /** Stored files read for the rollup (admins only). */
  rows?: number;
  /** The repositories the caller may read (absent when one folder was asked for). */
  repositories?: StorageTreeNode[];
  /** The folder asked for with `repo` + `path`; `null` when it holds no file. */
  node?: StorageTreeNode | null;
};

/** `GET /artifactory/api/search/artifact` (quick search by name). */
export type ArtifactSearchResult = { results: { uri: string }[] };

/** One hit of the name search asked with `X-Result-Detail: info`: the item's facts come along. */
export type ArtifactSearchInfo = {
  sha256?: string;
  quarantine?: string;
  downloadable?: boolean;
  uri: string;
  repo?: string;
  path?: string;
  size?: string;
  created?: string;
  lastModified?: string;
  lastDownloaded?: string;
  downloadUri?: string;
  /** Bad-checksum search: what the server calculated and what the client sent. */
  serverMd5?: string;
  clientMd5?: string;
  serverSha1?: string;
  clientSha1?: string;
};

/** `GET /artifactory/api/search/archive`: an entry and the archives holding it. */
export type ArchiveEntryResult = { entry: string; archiveUris?: string[] };
/** `GET /artifactory/api/search/dependency`: builds that used a file (by SHA-1). */
export type DependencyResult = { uri: string };

/** `GET /artifactory/api/search/pattern?pattern=repo:path`. */
export type PatternSearchResult = { repoUri?: string; sourcePattern?: string; files: string[] };

/** `GET /artifactory/api/build`: one entry per build name. */
export type BuildSummary = { uri: string; lastStarted?: string };
export type BuildList = { uri?: string; builds: BuildSummary[] };

/** `GET /lifecycle/api/v2/release_bundle/names` (release bundles v2). */
export type ReleaseBundleName = {
  release_bundle_name: string;
  project_key?: string;
  repository_key?: string;
  release_bundle_version_latest?: string;
  [extra: string]: unknown;
};
export type ReleaseBundleNames = { release_bundles: ReleaseBundleName[]; total?: number };

/**
 * `GET /lifecycle/api/v2/release_bundle/groups`: one summary per bundle name
 * (number of versions, the stages and statuses its versions are in).
 */
export type ReleaseBundleGroup = {
  release_bundle_name: string;
  project_key?: string;
  version_count?: number;
  stages?: string[];
  statuses?: string[];
  [extra: string]: unknown;
};
export type ReleaseBundleGroups = { release_bundles?: ReleaseBundleGroup[]; groups?: ReleaseBundleGroup[] };

/** One version of `GET /lifecycle/api/v2/release_bundle/records/{name}` (and `/latest`). */
export type ReleaseBundleRecord = {
  release_bundle_name?: string;
  release_bundle_version: string;
  /** Creation status: COMPLETED, PROCESSING, FAILED, … */
  status?: string;
  repository_key?: string;
  project_key?: string;
  created?: string;
  created_by?: string;
  /** Stage the version was last promoted to. */
  current_stage?: string;
  tag?: string;
  last_activity_time?: string;
  [extra: string]: unknown;
};
export type ReleaseBundleRecords = { release_bundles?: ReleaseBundleRecord[]; total?: number };

/** `GET /artifactory/api/pypi/<repo>/pypi/<pkg>/<ver>/json` (REQ-PYPI-025/026). */
export type PypiFile = {
  filename: string;
  packagetype?: string;
  url?: string;
  size?: number;
  digests?: { sha256?: string; md5?: string };
};
export type PypiVersionInfo = {
  info: {
    name: string;
    version: string;
    summary?: string | null;
    requires_python?: string | null;
    requires_dist?: string[] | null;
    license?: string | null;
    author?: string | null;
    home_page?: string | null;
    [extra: string]: unknown;
  };
  urls?: PypiFile[];
};

/** `GET /artifactory/api/docker/<repo>/v2/<image>/tags/list` (REQ-OCI-028). */
export type DockerTagList = { name: string; tags: string[] | null };

/** Image manifest stored as `<image>/<tag>/manifest.json` (REQ-OCI-038). */
export type OciDescriptor = { mediaType?: string; digest: string; size?: number };
export type ImageManifest = {
  schemaVersion?: number;
  mediaType?: string;
  config?: OciDescriptor;
  layers?: OciDescriptor[];
};
/** Index stored as `<image>/<tag>/list.manifest.json` for multi-arch tags. */
export type OciPlatform = { os?: string; architecture?: string; variant?: string };
export type ManifestList = {
  schemaVersion?: number;
  mediaType?: string;
  manifests: (OciDescriptor & { platform?: OciPlatform })[];
};
/** Image config blob (`sha256__<hex>` in the tag folder). */
export type ImageConfig = {
  os?: string;
  architecture?: string;
  created?: string;
  config?: { Labels?: Record<string, string> | null; [extra: string]: unknown };
  history?: { created?: string; created_by?: string; empty_layer?: boolean; comment?: string }[];
};

/** Item-created answer of a deploy (REQ-MAVEN-004); an exploded archive answers with no body. */
export type DeployResult = {
  repo?: string;
  path?: string;
  size?: string | number;
  downloadUri?: string;
  created?: string;
  checksums?: Checksums;
};

/** One item of an AQL `items.find(...)` answer (REQ-CLI-014..018); `path` is `"."` at the repository root. */
export type AqlItem = {
  repo: string;
  path: string;
  name: string;
  type?: "file" | "folder";
  size?: number;
  created?: string;
  modified?: string;
  updated?: string;
  /** Present when the query includes `"property"`. */
  properties?: { key: string; value?: string }[];
};
export type AqlResult<T = AqlItem> = {
  results: T[];
  range?: { start_pos: number; end_pos: number; total: number; limit?: number };
};
/** Coordinates of `GET /api/search/versions` and `/api/search/latestVersion` (GAVC style). */
export type VersionQuery = { g?: string; a?: string; v?: string; remote?: boolean; repos?: string };
export type VersionsResult = { results: { version: string; integration?: boolean }[] };

/**
 * One replication of a repository (`GET /artifactory/api/replications/{key}`):
 * a push target of a local repository (`url` is the target repository) or the
 * pull replication of a remote one (no `url`: it pulls from the upstream).
 * On a local repository `cronExp` and `enableEventReplication` are shared by
 * every target. `password` is never read back.
 */
export type ReplicationConfig = {
  url?: string;
  username?: string;
  password?: string;
  cronExp?: string;
  enabled?: boolean;
  syncDeletes?: boolean;
  syncProperties?: boolean;
  syncStatistics?: boolean;
  pathPrefix?: string;
  enableEventReplication?: boolean;
  socketTimeoutMillis?: number;
  repoKey?: string;
  replicationKey?: string;
  [extra: string]: unknown;
};
/** Body of `POST /artifactory/api/replications/multiple/{key}`: the schedule and every push target of a local repository. */
export type MultiPushReplication = { cronExp: string; enableEventReplication: boolean; replications: ReplicationConfig[] };
/** `never_run`, `incomplete`, `ok`, `inprogress` or `failure`. */
export type ReplicationState = string;
/** `GET /artifactory/api/replication/{key}`: the last run of the repository and of each push target. */
export type ReplicationStatus = {
  status?: ReplicationState;
  lastCompleted?: string;
  targets?: { url: string; repoKey?: string; status?: ReplicationState; lastCompleted?: string }[];
  [extra: string]: unknown;
};
/** `GET /artifactory/api/system/replications`: whether this site blocks push and pull replications. */
export type ReplicationBlockState = { blockPushReplications?: boolean; blockPullReplications?: boolean };

// --- system configuration descriptor sections (task 3.8) ---

/** A repository layout (`<repoLayouts><repoLayout>` of the system configuration). */
export type RepoLayout = {
  name: string;
  artifactPathPattern: string;
  distinctiveDescriptorPathPattern: boolean;
  descriptorPathPattern: string;
  folderIntegrationRevisionRegExp: string;
  fileIntegrationRevisionRegExp: string;
};
/** One allowed value of a property; `defaultValue` preselects it. */
export type PredefinedValue = { value: string; defaultValue: boolean };
/**
 * A property of a property set. `closedPredefinedValues` false = any value;
 * true = one of `predefinedValues`, several when `multipleChoice`.
 */
export type PropertyDefinition = {
  name: string;
  closedPredefinedValues: boolean;
  multipleChoice: boolean;
  predefinedValues: PredefinedValue[];
};
/**
 * An outbound proxy of the system configuration (task 9.3), referenced by key
 * from remote repositories and webhooks. The stored password is never read back:
 * `hasPassword` only says whether one is stored.
 */
export type ProxyConfig = {
  key: string;
  host: string;
  port: number;
  username: string;
  hasPassword: boolean;
  ntHost: string;
  domain: string;
  redirectedToHosts: string[];
  defaultProxy: boolean;
};

export type PropertySet = { name: string; visible: boolean; properties: PropertyDefinition[] };
/** Maven indexer (`<indexer>`): schedule and the repositories it indexes. */
export type MavenIndexer = { enabled: boolean; cronExp: string; includedRepositories: string[] };
/** Global per-package-type switches (`<packageSettings><rpm><weakDependencies>…`), by type then switch. */
export type PackageSettings = Record<string, Record<string, boolean>>;

/** Export of one repository to a folder on the server (task 3.9). */
export type RepositoryExportRequest = {
  repository: string;
  /** Absolute folder on the server; the export writes `<exportPath>/<repository>`. */
  exportPath: string;
  /** Also write the `.properties`/metadata files next to the binaries. */
  includeMetadata: boolean;
  /** Write a Maven `.m2`-compatible layout (checksums as `.sha1`/`.md5` files, no metadata folders). */
  m2: boolean;
  /** Log every file the server handles. */
  verbose: boolean;
};

/** Import from a folder on the server into one repository or, without `repo`, into every repository by sub-folder (task 3.9). */
export type RepositoryImportRequest = { path: string; repo?: string; metadata: boolean; verbose: boolean };

/** A background task of the server (`GET /artifactory/api/tasks`). */
export type SystemTask = {
  id: string;
  type: string;
  /** For example `scheduled`, `running`, `stopped`, `canceled`, `failed`, `finished`. */
  state: string;
  description?: string;
  nodeId?: string;
  started?: string;
  /** 0–100 when the task reports how far it is. */
  progress?: number;
};

/** Entry of `GET /access/api/v2/users` (task 5.1). */
export type UserListEntry = {
  username: string;
  email?: string;
  uri?: string;
  realm?: string;
  /** `enabled`, `disabled`, `locked` or `password_expired`. */
  status?: string;
  admin?: boolean;
};
export type UserListResponse = { users: UserListEntry[]; cursor?: string };

/** `GET /access/api/v2/users/{name}`. */
export type AccessUser = {
  username: string;
  email?: string;
  admin?: boolean;
  profile_updatable?: boolean;
  disable_ui_access?: boolean;
  internal_password_disabled?: boolean;
  realm?: string;
  status?: string;
  groups?: string[];
};

/** Body of `PUT /access/api/v2/users/{name}` (create or replace). */
export type UserWrite = {
  username: string;
  email: string;
  password?: string;
  admin: boolean;
  disable_ui_access: boolean;
  internal_password_disabled: boolean;
  groups: string[];
};

/** Body of `PATCH /access/api/v2/users/{name}`: only the fields that change. */
export type UserPatch = Partial<Pick<UserWrite, "email" | "admin" | "disable_ui_access" | "internal_password_disabled">>;

/** Entry of `GET /access/api/v2/groups` (task 5.2). */
export type GroupListEntry = { group_name: string; uri?: string };
export type GroupListResponse = { groups: GroupListEntry[]; cursor?: string };

/** `GET /access/api/v2/groups/{name}`. */
export type AccessGroup = {
  name: string;
  description?: string;
  auto_join?: boolean;
  admin_privileges?: boolean;
  /** `internal`, or the external provider (`ldap`, `saml`, …) the group comes from. */
  realm?: string;
  realm_attributes?: string;
  external_id?: string;
  members?: string[];
};

/** Body of `POST /access/api/v2/groups`. */
export type GroupCreate = {
  name: string;
  description: string;
  auto_join: boolean;
  admin_privileges: boolean;
  members: string[];
};

/** Body of `PATCH /access/api/v2/groups/{name}`: only the fields that change. */
export type GroupPatch = Partial<Pick<GroupCreate, "description" | "auto_join" | "admin_privileges">>;

/**
 * Permission of `/access/api/v2/permissions/{name}` (task 5.3). Each resource
 * type binds targets (a repository key or pseudo-key such as `ANY LOCAL`, the
 * build-info repository, a release-bundle repository or a destination) with
 * their include/exclude patterns to actions granted per user and per group.
 */
export type PermissionResourceType = "artifact" | "build" | "release_bundle" | "destination";
export type PermissionTarget = { include_patterns?: string[]; exclude_patterns?: string[] };
export type PermissionResource = {
  actions?: { users?: Record<string, string[]>; groups?: Record<string, string[]> };
  targets?: Record<string, PermissionTarget>;
};
export type AccessPermission = {
  name: string;
  resources?: Partial<Record<PermissionResourceType, PermissionResource>>;
  created_by?: string;
  modified_by?: string;
};
/** `GET /access/api/v2/permissions` page. */
export type PermissionListResponse = { permissions?: { name: string; uri?: string }[]; cursor?: string };
/** `GET /artifactory/api/v2/security/permissions` (read-only fallback). */
export type LegacyPermissionRef = { name: string; uri?: string };

/**
 * A role of `/access/api/v1/roles` (task 5.6). `type` is `PREDEFINED` or
 * `ADMIN` for built-in roles and `CUSTOM`/`CUSTOM_GLOBAL` for roles an admin
 * made; `actions` are names like `READ_REPOSITORY` or `DEPLOY_BUILD`.
 */
export type GlobalRole = {
  name: string;
  description?: string;
  type?: string;
  environments?: string[];
  actions?: string[];
};

/** One environment as `GET /access/api/v1/environments` (or a project's list) answers it (task 6.4). */
export type EnvironmentEntry = string | { name?: string; environment_name?: string; environmentName?: string } | null;
/** Bare list or wrapped; read tolerantly by `environmentNames`. */
export type EnvironmentListAnswer = EnvironmentEntry[] | { environments?: EnvironmentEntry[] } | null;

/** `GET /artifactory/api/build/{name}`: the runs of a build, newest first (REQ-CLI-035). */
export type BuildRuns = { uri?: string; buildsNumbers?: { uri: string; started?: string }[] };
/** A promotion entry of a run (`buildInfo.statuses`). */
export type BuildStatus = { status?: string; comment?: string; repository?: string; timestamp?: string; user?: string };
/** The published build-info of one run (REQ-CLI-033/036); only the fields the UI reads are typed. */
export type BuildInfo = {
  name: string;
  number: string;
  started?: string;
  url?: string;
  durationMillis?: number;
  agent?: { name?: string; version?: string };
  buildAgent?: { name?: string; version?: string };
  statuses?: BuildStatus[];
  modules?: BuildModule[];
  /** Environment (`buildInfo.env.*`) and system variables the CI server collected. */
  properties?: Record<string, string>;
  vcs?: BuildVcs[];
  vcsRevision?: string;
  vcsUrl?: string;
  issues?: BuildIssues;
  principal?: string;
  [extra: string]: unknown;
};
/** A file a module published or used (`modules[].artifacts|dependencies`). */
export type BuildFile = {
  id?: string;
  name?: string;
  type?: string;
  path?: string;
  originalDeploymentRepo?: string;
  sha1?: string;
  sha256?: string;
  md5?: string;
  scopes?: string[];
};
export type BuildModule = { id?: string; type?: string; artifacts?: BuildFile[]; dependencies?: BuildFile[] };
export type BuildVcs = { revision?: string; url?: string; branch?: string; message?: string };
export type BuildIssue = { key?: string; url?: string; summary?: string; aggregated?: boolean };
export type BuildIssues = { tracker?: { name?: string; version?: string }; aggregateBuildIssues?: boolean; affectedIssues?: BuildIssue[] };
/** One changed entry of a run diff: a file (name, checksums) or a property (key, value). */
export type BuildDiffEntry = {
  name?: string;
  key?: string;
  value?: string;
  diffValue?: string;
  sha1?: string;
  diffSha1?: string;
  status?: string;
  [extra: string]: unknown;
};
export type BuildDiffGroup = { new?: BuildDiffEntry[]; updated?: BuildDiffEntry[]; removed?: BuildDiffEntry[]; unchanged?: BuildDiffEntry[] };
/** `GET /artifactory/api/build/{name}/{number}?diff={other}`. */
export type BuildDiff = { artifacts?: BuildDiffGroup; dependencies?: BuildDiffGroup; properties?: BuildDiffGroup };
/** `POST /artifactory/api/build/promote/{name}/{number}`. */
export type BuildPromotionRequest = {
  status: string;
  comment?: string;
  ciUser?: string;
  dryRun: boolean;
  sourceRepo?: string;
  targetRepo?: string;
  copy: boolean;
  artifacts: boolean;
  dependencies: boolean;
  failFast: boolean;
};
export type BuildPromotionResult = { messages?: { level?: string; message?: string }[] };
/** `POST /artifactory/api/archive/buildArtifacts`. */
export type BuildArchiveRequest = { buildName: string; buildNumber: string; archiveType: "zip"; project?: string };
/** `GET /artifactory/api/build/{name}/{number}`. */
export type BuildRunAnswer = { uri?: string; buildInfo: BuildInfo };
/** `POST /artifactory/api/build/delete`. */
export type BuildDeleteRequest = { project?: string; buildName: string; buildNumbers: string[]; deleteArtifacts: boolean; deleteAll: boolean };
/** `POST /artifactory/api/build/retention/{name}`. */
export type BuildRetentionRequest = { count: number; deleteBuildArtifacts: boolean };

/** One build run of a release bundle created from builds. */
export type ReleaseBundleBuildSource = { build_name: string; build_number: string; build_repository?: string; include_dependencies?: boolean };
/** One bundle version of a release bundle created from other release bundles. */
export type ReleaseBundleBundleSource = { release_bundle_name: string; release_bundle_version: string; project_key?: string; repository_key?: string };
/** One file of a release bundle created from artifacts. */
export type ReleaseBundleArtifactSource = { path: string; sha256?: string };
/** `POST /lifecycle/api/v2/release_bundle` (task 8.2). */
export type ReleaseBundleCreateRequest = {
  release_bundle_name: string;
  release_bundle_version: string;
  source_type: "builds" | "release_bundles" | "artifacts" | "aql";
  source: {
    builds?: ReleaseBundleBuildSource[];
    release_bundles?: ReleaseBundleBundleSource[];
    artifacts?: ReleaseBundleArtifactSource[];
    aql?: string;
  };
};
export type ReleaseBundleCreateAnswer = {
  repository_key?: string;
  release_bundle_name?: string;
  release_bundle_version?: string;
  created?: string;
  [extra: string]: unknown;
};
/** One entry of `GET /artifactory/api/security/keypair`. */
export type KeyPair = { pairName: string; pairType?: string; alias?: string; publicKey?: string; [extra: string]: unknown };
/** Body of `POST /artifactory/api/security/keypair` and `…/keypair/verify`. */
export type KeyPairCreate = { pairName: string; pairType: "GPG" | "RSA"; alias: string; publicKey: string; privateKey: string; passphrase?: string };
/** One entry of `GET /artifactory/api/security/keys/trusted` (`{keys:[…]}`; dates as ISO text or epoch milliseconds). */
export type TrustedKey = {
  kid?: string;
  alias?: string;
  fingerprint?: string;
  key?: string;
  issued_on?: string | number;
  issued_by?: string;
  valid_until?: string | number;
  [extra: string]: unknown;
};
/** One entry of `GET /artifactory/api/system/security/certificates`. */
export type CertificateInfo = {
  certificateAlias: string;
  issuedTo?: string;
  issuedBy?: string;
  issuedOn?: string;
  validUntil?: string;
  fingerprint?: string;
  [extra: string]: unknown;
};

/**
 * One file of a release bundle version: `artifacts` of the version record, or
 * `GET /lifecycle/api/v2/release_bundle/received/{name}/{version}/artifacts`
 * for a received version (task 8.3; shape assumed, the spec lists the paths only).
 */
export type ReleaseBundleArtifact = {
  path: string;
  repository_key?: string;
  package_type?: string;
  package_name?: string;
  package_version?: string;
  sha256?: string;
  size?: number;
  source_build?: { name: string; number: string };
  source_release_bundle?: { name: string; version: string };
  evidence_count?: number;
  evidence_verified?: boolean;
  [extra: string]: unknown;
};
export type ReleaseBundleArtifacts = { artifacts?: ReleaseBundleArtifact[]; total?: number };

/** `GET /lifecycle/api/v2/release_bundle/records/{name}/{version}` (task 8.3; extra fields assumed). */
export type ReleaseBundleVersion = ReleaseBundleRecord & {
  /** Created on this site or received from another one. */
  origin?: "created" | "received";
  /** The creation request (Spec tab). */
  source_type?: ReleaseBundleCreateRequest["source_type"];
  source?: ReleaseBundleCreateRequest["source"];
  properties?: Record<string, string[]>;
  artifacts?: ReleaseBundleArtifact[];
};
/** `GET /lifecycle/api/v2/release_bundle/statuses/{name}/{version}`. */
export type ReleaseBundleStatus = { status?: string; messages?: { text?: string; message?: string }[]; [extra: string]: unknown };
/** `GET /lifecycle/api/v2/release_bundle/signatures/{name}/{version}` (shape assumed). */
export type ReleaseBundleSignature = { key_name?: string; key_type?: string; verified?: boolean; [extra: string]: unknown };
/** `PATCH /lifecycle/api/v2/release_bundle`: set or delete properties of a version (shape assumed). */
export type ReleaseBundlePatch = {
  release_bundle_name: string;
  release_bundle_version: string;
  properties?: Record<string, string[]>;
  deleted_properties?: string[];
};

/**
 * `GET /access/api/v2/lifecycle?project=` (task 8.4). The stages of the
 * lifecycle by category, in order; only `promote` stages take promotions.
 * Older answers list `promote_stages` and a `release_stage` instead (assumed).
 */
export type LifecycleStageRef = string | { name?: string; scope?: string; [extra: string]: unknown };
export type LifecycleAnswer = {
  categories?: { category?: string; stages?: LifecycleStageRef[] }[];
  promote_stages?: LifecycleStageRef[];
  release_stage?: string;
  [extra: string]: unknown;
};

/**
 * A stage of `/access/api/v2/stages` (task 8.6). `scope` is `global` or `project`
 * (then `project_key`); `category` `promote` (can be in the lifecycle) or `code`.
 * `environment` and `used_in_lifecycles` are assumed, as the spec lists only the paths.
 */
export type Stage = {
  name: string;
  scope?: string;
  project_key?: string;
  category?: string;
  repositories?: string[];
  environment?: string;
  used_in_lifecycles?: string[];
  [extra: string]: unknown;
};
/** Body of `POST /access/api/v2/stages` (assumed shape). */
export type StageCreateRequest = { name: string; scope: "global" | "project"; project_key?: string; category: "promote" | "code"; repositories: string[] };
/** Body of `PATCH /access/api/v2/stages/{name}` (assumed shape). */
export type StagePatch = { repositories: string[] };
/** Body of `PATCH /access/api/v2/lifecycle` (assumed): the promote stages in order; the release stage stays last on its own. */
export type LifecyclePatch = { promote_stages: string[] };

/** Body of `POST /lifecycle/api/v2/promotion/records/{name}/{version}` (copy/move goes in `?operation=`). */
export type PromotionRequest = {
  environment: string;
  included_repository_keys?: string[];
  excluded_repository_keys?: string[];
  overwrite_existing_artifacts?: boolean;
};
/** Answer of a promotion; `created_millis` identifies it for `/promotion/statuses` (assumed). */
export type PromotionAnswer = {
  release_bundle_name?: string;
  release_bundle_version?: string;
  environment?: string;
  created?: string;
  created_millis?: number;
  [extra: string]: unknown;
};
/** `GET /lifecycle/api/v2/promotion/statuses/{name}/{version}/{id}` (shape assumed like a promotion record). */
export type PromotionStatus = {
  status?: string;
  environment?: string;
  messages?: { text?: string; message?: string }[];
  evaluations?: PromotionEvaluation[];
  [extra: string]: unknown;
};

/** One path mapping of a release bundle export: a regular expression on the file path and its replacement (`$1` …). */
export type ExportPathMapping = { input: string; output: string };
/** `POST /lifecycle/api/v2/release_bundle/export/{name}/{version}` body (task 8.5; shape assumed). */
export type ReleaseBundleExportRequest = { modifications?: { mappings: ExportPathMapping[] } };
/**
 * `GET /lifecycle/api/v2/release_bundle/export/{name}/{version}/status` (task 8.5; shape assumed): `status`
 * NOT_TRIGGERED, IN_PROGRESS, COMPLETED or FAILED; a completed export has the archive's `download_url`.
 */
export type ReleaseBundleExportStatus = {
  status?: string;
  download_url?: string;
  relative_url?: string;
  exported?: string;
  exported_by?: string;
  progress?: number;
  messages?: { text?: string; message?: string }[];
  [extra: string]: unknown;
};
/** `POST /lifecycle/api/v2/release_bundle/import` answer (task 8.5; shape assumed). */
export type ReleaseBundleImportAnswer = {
  status?: string;
  release_bundle_name?: string;
  release_bundle_version?: string;
  messages?: { text?: string; message?: string }[];
  [extra: string]: unknown;
};

/**
 * One evidence record as the evidence list calls return it (task 8.7, assumed
 * shape: the spec lists only the paths). `subject.repo_path` is the file it is
 * attached to (`<repo>/<path>`); bundle and build evidence name the entity.
 */
export type EvidenceRecord = {
  id: string;
  name?: string;
  predicate_type?: string;
  predicate_slug?: string;
  subject?: { repo_path?: string; sha256?: string; entity?: string };
  created_at?: string;
  created_by?: string;
  verified?: boolean;
  download_path?: string;
  signing_key?: { alias?: string; algorithm?: string; fingerprint?: string; public_key?: string };
};

/** The list answer of the subject, search and entity calls: `{evidence: [...]}` or an array (assumed). */
export type EvidenceList = EvidenceRecord[] | { evidence?: EvidenceRecord[] };

/** `GET /evidence/api/v1/evidence-by-id/{id}`: the record with its predicate and in-toto statement (assumed). */
export type EvidenceDetail = EvidenceRecord & {
  predicate?: unknown;
  /** The evidence specification: the in-toto statement it was signed as. */
  spec?: unknown;
  signature?: { key_id?: string; algorithm?: string; signed_at?: string };
};

/** Query of `GET /evidence/api/v1/evidence-search` (assumed parameter names). */
export type EvidenceSearchQuery = {
  repository_key?: string;
  package_type?: string;
  package_name?: string;
  package_version?: string;
};

/** A GraphQL answer of `POST /onemodel/api/v1/graphql`. */
export type GraphqlAnswer<T> = { data?: T | null; errors?: { message?: string }[] };

/** Header of an answer of the package index: when it was built and whether a rebuild runs. */
export type PackageIndexStamp = { computedAt: string; ageSeconds: number; refreshing: boolean };

/** Last visible publication of a package or image, including the repository that received it. */
export type RecentRelease = {
  type: string;
  typeLabel: string;
  name: string;
  version: string;
  repo: string;
  modified: string;
};

export type RecentReleases = PackageIndexStamp & { packages: RecentRelease[]; images: RecentRelease[] };

/** One row of the package index (`GET api/v1/packages/index`, Arsenal). */
export type PackageIndexRow = {
  /** Package type, lowercase: the route segment. */
  type: string;
  typeLabel: string;
  name: string;
  latest: string;
  versionCount: number;
  repos: string[];
  modified?: string;
  skill?: boolean;
};

/** Filters and page of the package index; `repos` is a project scope (all readable repositories when absent). */
export type PackageIndexQuery = { repos?: string[]; q?: string; type?: string; repo?: string; offset: number; limit: number };

export type PackageIndexPage = PackageIndexStamp & {
  /** Visible packages before `q`, `type` and `repo`. */
  all: number;
  /** Of those, the ones that pass the filters. */
  total: number;
  offset: number;
  limit: number;
  types: { type: string; label: string }[];
  repositories: string[];
  packages: PackageIndexRow[];
};

/** A file of a package version in the package index. */
export type PackageIndexFile = { repo: string; path: string; name: string; size: number; modified?: string; props: ItemProperties };

/** One package of the index with every visible version, newest first (`GET api/v1/packages/index/package`). */
export type PackageIndexPackage = Omit<PackageIndexRow, "versionCount" | "skill"> & {
  skill: boolean;
  versions: { version: string; repos: string[]; size: number; modified?: string; skill: boolean; files: PackageIndexFile[] }[];
};

