import type {
  EvidenceDetail,
  AccessGroup,
  GlobalRole,
  AccessPermission,
  AccessToken,
  AccessUser,
  CurrentUser,
  FileList,
  MavenIndexer,
  PackageSettings,
  PropertySet,
  RepoLayout,
  Stage,
  PrincipalPermission,
  Project,
  ReleaseBundleName,
  PromotionRecord,
  ReleaseBundleArtifact,
  ReleaseBundleRecord,
  ReleaseBundleVersion,
  ReplicationStatus,
  RepositoryConfig,
  StorageInfo,
  StorageTreeNode,
  StorageItem,
  BuildInfo,
  StorageStats,
  SystemTask,
} from "../api/types";

export const mockUser: CurrentUser = {
  id: "00000000-0000-4000-8000-000000000001",
  username: "admin",
  email: "admin@arsenal.local",
  display_name: "Arsenal Admin",
  is_admin: true,
  totp_enabled: false,
};

export const mockRepos: RepositoryConfig[] = [
  {
    key: "libs-release-local",
    rclass: "local",
    packageType: "maven",
    description: "Release builds",
    projectKey: "alpha",
    replications: [
      {
        url: "https://arsenal-dr.example.test/artifactory/libs-release-local",
        username: "replicator",
        enabled: true,
        cronExp: "0 0 2 * * ?",
        enableEventReplication: true,
        syncDeletes: true,
        syncProperties: true,
        syncStatistics: false,
        pathPrefix: "",
        socketTimeoutMillis: 15000,
      },
    ],
  },
  {
    key: "npm-remote",
    rclass: "remote",
    packageType: "npm",
    url: "https://registry.npmjs.org",
    offline: true,
    proxy: "corp-proxy",
    replications: [{ enabled: true, cronExp: "0 0 0/6 * * ?", syncDeletes: false, syncProperties: true, pathPrefix: "", enableEventReplication: false }],
  },
  { key: "pypi-local", rclass: "local", packageType: "pypi", projectKey: "beta" },
  { key: "docker-virtual", rclass: "virtual", packageType: "docker", repositories: ["docker-local"] },
  {
    key: "libs-federated",
    rclass: "federated",
    packageType: "generic",
    description: "Shared across sites",
    replications: [{ url: "https://arsenal-dr.example.test/artifactory/libs-federated", enabled: true }],
    members: [
      { url: "https://arsenal-eu.example.test/artifactory/libs-federated", enabled: false },
      { url: "https://arsenal.example.test/artifactory/libs-federated", enabled: true },
    ],
  },
  { key: "libs-virtual", rclass: "virtual", packageType: "maven", repositories: ["libs-release-local"], excludesPattern: "com/internal/**", defaultDeploymentRepo: "libs-release-local" },
  { key: "docker-local", rclass: "local", packageType: "docker", description: "Container images" },
  {
    key: "debian-local",
    rclass: "local",
    packageType: "debian",
    replications: [
      {
        url: "https://arsenal-dr.example.test/artifactory/debian-local",
        username: "replicator",
        enabled: true,
        cronExp: "0 30 1 ? * MON-FRI",
        enableEventReplication: false,
        syncDeletes: false,
        syncProperties: true,
        syncStatistics: true,
        pathPrefix: "pool/",
        socketTimeoutMillis: 15000,
      },
      {
        url: "https://arsenal-us.example.test/artifactory/debian-mirror",
        enabled: false,
        cronExp: "0 30 1 ? * MON-FRI",
        enableEventReplication: false,
        syncDeletes: false,
        syncProperties: false,
        syncStatistics: false,
        socketTimeoutMillis: 30000,
      },
    ],
  },
  { key: "helm-local", rclass: "local", packageType: "helm" },
  { key: "conda-local", rclass: "local", packageType: "conda" },
  { key: "cran-local", rclass: "local", packageType: "cran", blackedOut: true },
  { key: "ansible-local", rclass: "local", packageType: "ansible", description: "Ansible collections" },
  { key: "chef-local", rclass: "local", packageType: "chef", description: "Chef cookbooks" },
  { key: "skills-local", rclass: "local", packageType: "generic", description: "Agent skills" },
];

/** Last activity per repository (`GET /artifactory/api/v3/repositories`). */
export const mockRepoActivity: Record<string, string> = {
  "libs-release-local": "2026-11-20T09:30:00Z",
  "npm-remote": "2026-10-02T14:00:00Z",
  "docker-local": "2026-11-18T08:15:00Z",
  "libs-federated": "2026-11-01T12:00:00Z",
};

const displayType: Record<string, string> = {
  maven: "Maven",
  npm: "Npm",
  pypi: "Pypi",
  docker: "Docker",
  generic: "Generic",
  debian: "Debian",
  helm: "Helm",
  conda: "Conda",
  cran: "CRAN",
  ansible: "Ansible",
  chef: "Chef",
};
export const toSummary = (r: RepositoryConfig) => ({
  key: r.key,
  type: r.rclass.toUpperCase(),
  description: r.description,
  url: r.url ?? `http://127.0.0.1:15173/artifactory/${r.key}`,
  packageType: displayType[r.packageType] ?? r.packageType,
});

// --- package-type metadata (task 2.4) ---

const hex = (c: string) => c.repeat(64);
/** Container image `app` in docker-local: tag `1.0` (one image), tag `multi` (two platforms, one stored). */
export const DOCKER = {
  config: `sha256:${hex("c")}`,
  layers: [`sha256:${hex("1")}`, `sha256:${hex("2")}`],
  manifestDigest: `sha256:${hex("d")}`,
  amd64: `sha256:${hex("a")}`,
  arm64: `sha256:${hex("b")}`,
  listDigest: `sha256:${hex("e")}`,
};

/** Folders and files of the package-type repositories, as `<repo>/<path>` → item. */
function packageStorage(): Record<string, StorageItem> {
  const files: Record<string, number> = {
    "docker-local/app/1.0/manifest.json": 690,
    [`docker-local/app/1.0/${DOCKER.config.replace(":", "__")}`]: 1470,
    [`docker-local/app/1.0/${DOCKER.layers[0].replace(":", "__")}`]: 3_000_000,
    [`docker-local/app/1.0/${DOCKER.layers[1].replace(":", "__")}`]: 25_000,
    "docker-local/app/multi/list.manifest.json": 740,
    [`docker-local/app/${DOCKER.amd64}/manifest.json`]: 690,
    "pypi-local/requests/2.32.0/requests-2.32.0-py3-none-any.whl": 64_000,
    "pypi-local/requests/2.32.0/requests-2.32.0.tar.gz": 130_000,
    "pypi-local/misc/notes.txt": 12,
    "debian-local/pool/hello_1.0_amd64.deb": 52_000,
    "debian-local/pool/broken_0.1_amd64.deb": 1_000,
    "helm-local/demo-0.3.0.tgz": 4_200,
    "conda-local/noarch/tool-1.0-py_0.tar.bz2": 9_000,
    "cran-local/src/contrib/mypkg_1.0.tar.gz": 15_000,
    "skills-local/pdf-tools/1.0.0/SKILL.md": 420,
    "skills-local/pdf-tools/1.0.0/pdf-tools-1.0.0.zip": 18_000,
    "skills-local/pdf-tools/0.9.0/SKILL.md": 300,
  };
  const out: Record<string, StorageItem> = {};
  const folder = (key: string) => {
    const [repo, ...segs] = key.split("/");
    return (out[segs.length ? key : `${repo}/`] ??= { repo, path: `/${segs.join("/")}`, children: [] });
  };
  for (const [key, size] of Object.entries(files)) {
    const [repo, ...segs] = key.split("/");
    out[key] = { repo, path: `/${segs.join("/")}`, size: String(size), lastModified: "2026-11-10T08:00:00.000Z", createdBy: "ci-bot" };
    for (let i = segs.length; i >= 1; i--) {
      const parent = folder([repo, ...segs.slice(0, i - 1)].join("/"));
      const uri = `/${segs[i - 1]}`;
      if (!parent.children!.some((c) => c.uri === uri)) parent.children!.push({ uri, folder: i < segs.length });
    }
  }
  return out;
}

/** Stored JSON files served by `GET /artifactory/<repo>/<path>`. */
export const mockContent: Record<string, unknown> = {
  "skills-local/pdf-tools/1.0.0/SKILL.md": [
    "---",
    "name: pdf-tools",
    'description: "Split, merge and fill PDF forms."',
    "license: Apache-2.0",
    "allowed-tools:",
    "  - Read",
    "  - Bash",
    "---",
    "# PDF tools",
    "",
    "Use this skill to split, merge and fill PDF documents.",
  ].join("\n"),
  "docker-local/app/1.0/manifest.json": {
    schemaVersion: 2,
    mediaType: "application/vnd.oci.image.manifest.v1+json",
    config: { mediaType: "application/vnd.oci.image.config.v1+json", digest: DOCKER.config, size: 1470 },
    layers: [
      { mediaType: "application/vnd.oci.image.layer.v1.tar+gzip", digest: DOCKER.layers[0], size: 3_000_000 },
      { mediaType: "application/vnd.oci.image.layer.v1.tar+gzip", digest: DOCKER.layers[1], size: 25_000 },
    ],
  },
  [`docker-local/app/1.0/${DOCKER.config.replace(":", "__")}`]: {
    os: "linux",
    architecture: "amd64",
    created: "2026-11-09T10:00:00Z",
    config: { Labels: { "org.opencontainers.image.version": "1.0", maintainer: "team-a" } },
    history: [
      { created: "2026-11-01T00:00:00Z", created_by: "/bin/sh -c #(nop) ADD file:base in / " },
      { created: "2026-11-01T00:00:01Z", created_by: '/bin/sh -c #(nop)  CMD ["sh"]', empty_layer: true },
      { created: "2026-11-09T10:00:00Z", created_by: "COPY app /usr/local/bin/app # buildkit" },
    ],
  },
  "docker-local/app/multi/list.manifest.json": {
    schemaVersion: 2,
    mediaType: "application/vnd.oci.image.index.v1+json",
    manifests: [
      { mediaType: "application/vnd.oci.image.manifest.v1+json", digest: DOCKER.amd64, size: 690, platform: { os: "linux", architecture: "amd64" } },
      { mediaType: "application/vnd.oci.image.manifest.v1+json", digest: DOCKER.arm64, size: 692, platform: { os: "linux", architecture: "arm64", variant: "v8" } },
    ],
  },
};

/** PyPI JSON API answers, keyed `<repo>/<project>/<version>`. */
export const mockPypi: Record<string, unknown> = {
  "pypi-local/requests/2.32.0": {
    info: {
      name: "requests",
      version: "2.32.0",
      summary: "Python HTTP for Humans.",
      requires_python: ">=3.8",
      requires_dist: ["charset-normalizer<4,>=2", "idna<4,>=2.5", "urllib3<3,>=1.21.1"],
      license: "Apache-2.0",
      author: "Kenneth Reitz",
      home_page: "https://requests.readthedocs.io",
    },
    urls: [
      { filename: "requests-2.32.0-py3-none-any.whl", packagetype: "bdist_wheel", size: 64_000 },
      { filename: "requests-2.32.0.tar.gz", packagetype: "sdist", size: 130_000 },
    ],
  },
};

export const mockStorage: Record<string, StorageItem> = {
  "libs-release-local/": {
    repo: "libs-release-local",
    path: "/",
    children: [
      { uri: "/com", folder: true },
      { uri: "/org", folder: true },
    ],
  },
  "libs-release-local/org": { repo: "libs-release-local", path: "/org", children: [{ uri: "/acme", folder: true }] },
  "libs-release-local/org/acme": { repo: "libs-release-local", path: "/org/acme", children: [{ uri: "/demo", folder: true }] },
  "libs-release-local/org/acme/demo": {
    repo: "libs-release-local",
    path: "/org/acme/demo",
    children: [{ uri: "/1.2.0", folder: true }],
  },
  "libs-release-local/org/acme/demo/1.2.0": {
    repo: "libs-release-local",
    path: "/org/acme/demo/1.2.0",
    children: [{ uri: "/demo-1.2.0.jar", folder: false }],
  },
  "libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar": {
    repo: "libs-release-local",
    path: "/org/acme/demo/1.2.0/demo-1.2.0.jar",
    size: "4096",
    created: "2026-11-02T09:00:00.000Z",
    createdBy: "ci-bot",
    lastModified: "2026-11-02T09:00:00.000Z",
    modifiedBy: "ci-bot",
    mimeType: "application/java-archive",
    checksums: {
      sha1: "8843d7f92416211de9ebb963ff4ce28125932878",
      md5: "d41d8cd98f00b204e9800998ecf8427e",
      sha256: "c3ab8ff13720e8ad9047dd39466b3c8974e592c2fa383d4a3960714caef0c4f2",
    },
    originalChecksums: { sha1: "8843d7f92416211de9ebb963ff4ce28125932878" },
  },
  "libs-release-local/com": {
    repo: "libs-release-local",
    path: "/com",
    children: [{ uri: "/example-1.0.jar", folder: false }],
  },
  "npm-remote-cache/": { repo: "npm-remote-cache", path: "/", children: [{ uri: "/lodash", folder: true }] },
  "npm-remote-cache/lodash": {
    repo: "npm-remote-cache",
    path: "/lodash",
    children: [{ uri: "/lodash-4.17.21.tgz", folder: false }],
  },
  "npm-remote-cache/lodash/lodash-4.17.21.tgz": {
    repo: "npm-remote-cache",
    path: "/lodash/lodash-4.17.21.tgz",
    size: "2048",
    lastModified: "2026-10-01T08:00:00.000Z",
  },
  "libs-federated/": { repo: "libs-federated", path: "/", children: [{ uri: "/release.zip", folder: false }] },
  ...packageStorage(),
  "libs-release-local/com/example-1.0.jar": {
    repo: "libs-release-local",
    path: "/com/example-1.0.jar",
    size: "1024",
    lastModified: "2026-11-01T10:00:00.000Z",
    checksums: { sha1: "da39a3ee5e6b4b0d3255bfef95601890afd80709", md5: "9e107d9d372bb6826bd81d3542a419d6" },
    originalChecksums: { sha1: "0000000000000000000000000000000000000000" },
  },
};

/**
 * The trash can (`auto-trashcan`), laid out as `<repo>/<path>` of the deleted
 * item; deleting from a local repository moves items here (see handlers).
 */
export const mockTrash: Record<string, StorageItem> = {
  "auto-trashcan/": { repo: "auto-trashcan", path: "/", children: [{ uri: "/libs-release-local", folder: true }] },
  "auto-trashcan/libs-release-local": {
    repo: "auto-trashcan",
    path: "/libs-release-local",
    children: [{ uri: "/old", folder: true }],
  },
  "auto-trashcan/libs-release-local/old": {
    repo: "auto-trashcan",
    path: "/libs-release-local/old",
    children: [
      { uri: "/old-0.9.jar", folder: false },
      { uri: "/notes.txt", folder: false },
    ],
  },
  "auto-trashcan/libs-release-local/old/old-0.9.jar": {
    repo: "auto-trashcan",
    path: "/libs-release-local/old/old-0.9.jar",
    size: "512",
    created: "2026-11-10T12:00:00.000Z",
    lastModified: "2026-10-01T12:00:00.000Z",
  },
  "auto-trashcan/libs-release-local/old/notes.txt": {
    repo: "auto-trashcan",
    path: "/libs-release-local/old/notes.txt",
    size: "12",
    created: "2026-11-11T08:30:00.000Z",
  },
};

/** Properties the server sets on items it moves to the trash can. */
export const mockTrashProperties: Record<string, Record<string, string[]>> = {
  "auto-trashcan/libs-release-local/old/old-0.9.jar": {
    "trash.time": [String(Date.parse("2026-11-10T12:00:00.000Z"))],
    "trash.deletedBy": ["dev"],
    "trash.originalRepository": ["libs-release-local"],
    "trash.originalPath": ["old/old-0.9.jar"],
  },
};

/** Upstream listings of remote repositories (`?list&deep=0`), keyed `<repo>/<path>`. */
export const mockUpstream: Record<string, FileList> = {
  "npm-remote/": {
    files: [
      { uri: "/lodash", folder: true },
      { uri: "/react", folder: true },
    ],
  },
  "npm-remote/lodash": {
    files: [
      { uri: "/lodash-4.17.21.tgz", folder: false, size: 2048, lastModified: "2026-10-01T08:00:00.000Z" },
      { uri: "/lodash-4.17.20.tgz", folder: false, size: 2000, lastModified: "2026-09-01T08:00:00.000Z" },
    ],
  },
};

export const mockTokens: AccessToken[] = [
  {
    token_id: "tok-1",
    subject: "admin",
    description: "CI pipeline",
    expiry: 1_893_456_000,
    issued_at: 1_763_000_000,
    refreshable: true,
    scope: "applied-permissions/user",
  },
  {
    token_id: "tok-2",
    subject: "arsenal@01/users/ci-bot",
    description: "Deployers group token",
    expiry: 1_893_456_000,
    issued_at: 1_763_100_000,
    last_used: 1_763_500_000,
    refreshable: true,
    scope: "applied-permissions/groups:deployers,readers",
  },
  {
    token_id: "tok-3",
    subject: "arsenal@01/users/alpha-dev",
    description: "Alpha project developer",
    issued_at: 1_763_200_000,
    refreshable: true,
    scope: "applied-permissions/roles:alpha:developer",
  },
  {
    token_id: "tok-4",
    subject: "dev",
    description: "Old laptop",
    expiry: 1_700_000_000,
    issued_at: 1_690_000_000,
    refreshable: true,
    scope: "applied-permissions/user",
  },
];

/** Default lifetime of new tokens (seconds) served by the mock. */
export const mockTokenDefaultExpiry = 31_536_000;

export const mockProjects: Project[] = [
  {
    project_key: "alpha",
    display_name: "Alpha",
    description: "First project",
    admin_privileges: { manage_members: true, manage_resources: true, index_resources: false },
    storage_quota_bytes: 2 * 1024 ** 3,
  },
  {
    project_key: "beta",
    display_name: "Beta",
    admin_privileges: { manage_members: true, manage_resources: false, index_resources: false },
    storage_quota_bytes: 1024 ** 3,
  },
  { project_key: "gamma", display_name: "Gamma", description: "No repositories yet", storage_quota_bytes: -1 },
];

/** Repository shares (task 6.3): the projects each repository is shared with. */
export type MockRepoShare = { project: string; readOnly: boolean; sharedAt: string; internalRemote?: boolean };
export const mockRepoShares: Record<string, MockRepoShare[]> = {
  "libs-release-local": [{ project: "beta", readOnly: true, sharedAt: "2026-10-01T08:00:00.000Z" }],
  "pypi-local": [{ project: "alpha", readOnly: false, sharedAt: "2026-11-02T12:30:00.000Z" }],
};

/** Project roles (task 6.2): the admin role of every project plus each project's own custom roles. */
export const mockProjectAdminRole: GlobalRole = {
  name: "Project Admin",
  description: "Manages the project",
  type: "ADMIN",
  environments: ["DEV", "PROD"],
  actions: ["READ_REPOSITORY", "ANNOTATE_REPOSITORY", "DEPLOY_CACHE_REPOSITORY", "DELETE_OVERWRITE_REPOSITORY", "READ_BUILD", "DEPLOY_BUILD", "DELETE_BUILD"],
};
export const mockProjectRoles: Record<string, GlobalRole[]> = {
  alpha: [
    { name: "QA tester", description: "Reads and annotates test builds", type: "CUSTOM", environments: ["DEV"], actions: ["READ_BUILD", "ANNOTATE_BUILD", "READ_REPOSITORY"] },
  ],
};

/** Project members (task 6.2): users and groups with their project roles. */
export const mockProjectMembers: Record<string, { users: { name: string; roles: string[] }[]; groups: { name: string; roles: string[] }[] }> = {
  alpha: {
    users: [
      { name: "admin", roles: ["Project Admin"] },
      { name: "dev", roles: ["Developer", "QA tester"] },
    ],
    groups: [{ name: "readers", roles: ["Viewer"] }],
  },
};

/** Used space per repository in the storage summary (task 6.1); others report 0. */
export const mockRepoSizes: Record<string, { usedSpace: string; usedSpaceInBytes?: number; filesCount: number; foldersCount?: number }> = {
  "libs-release-local": { usedSpace: "2.5 GB", usedSpaceInBytes: 2.5 * 1024 ** 3, filesCount: 12, foldersCount: 5 },
  "pypi-local": { usedSpace: "870 MB", filesCount: 4 },
  "docker-local": { usedSpace: "1.1 GB", usedSpaceInBytes: Math.round(1.1 * 1024 ** 3), filesCount: 40 },
};

/** The storage rollup of a mock repository: the size from {@link mockRepoSizes}; libs-release-local has folders. */
export function mockStorageTreeNode(key: string): StorageTreeNode {
  const files = mockRepoSizes[key]?.filesCount ?? 0;
  const bytes = mockRepoSizes[key]?.usedSpaceInBytes ?? 0;
  const node: StorageTreeNode = { name: key, files, bytes, stored: bytes };
  if (key !== "libs-release-local") return node;
  const acme = { name: "acme", files: 10, bytes: 2 * 1024 ** 3, stored: 1024 ** 3 };
  return { ...node, stored: 2 * 1024 ** 3, children: [{ name: "org", files: 12, bytes, stored: 2 * 1024 ** 3, children: [acme], more: 2 }] };
}

export const mockStorageInfo: StorageInfo = {
  binariesSummary: { binariesCount: "12", binariesSize: "3.4 MB", artifactsCount: "15", artifactsSize: "5.1 MB", optimization: "33.33%", itemsCount: "21" },
  fileStoreSummary: { storageType: "file-system", totalSpace: "100 GB", usedSpace: "4.4 GB", freeSpace: "95.6 GB" },
};

/** Files the name and pattern searches look through (`<repo>/<path>`). */
export const mockFiles: string[] = [
  "libs-release-local/com/example-1.0.jar",
  "libs-release-local/com/example-1.0.pom",
  "pypi-local/requests/2.32.0/requests-2.32.0.tar.gz",
  "pypi-local/requests/2.32.0/requests-2.32.0-py3-none-any.whl",
];

/** Published builds (tasks 7.1, 7.2): each with its project and its runs' build-info, newest first. */
export type MockBuild = { name: string; projectKey?: string; runs: BuildInfo[] };
const run = (name: string, number: string, started: string, extra: Partial<BuildInfo> = {}): BuildInfo => ({
  name,
  number,
  started,
  agent: { name: "Generic CI", version: "2.4" },
  buildAgent: { name: "Maven", version: "3.9.9" },
  url: `https://ci.example.test/${name}/runs/${number}`,
  durationMillis: 184_000,
  modules: [],
  statuses: [],
  ...extra,
});
export const mockBuildData: MockBuild[] = [
  {
    name: "arsenal-backend",
    projectKey: "alpha",
    runs: [
      run("arsenal-backend", "42", "2026-11-20T09:30:00.000Z", {
        statuses: [
          { status: "staged", repository: "libs-staging-local", timestamp: "2026-11-20T10:00:00.000Z", user: "ci-bot" },
          { status: "released", repository: "libs-release-local", timestamp: "2026-11-20T12:00:00.000Z", user: "admin", comment: "Release 1.2.0" },
        ],
        principal: "ci-bot",
        modules: [
          {
            id: "org.acme:demo:1.2.0",
            type: "maven",
            artifacts: [
              { name: "demo-1.2.0.jar", type: "jar", sha1: "1".repeat(40), sha256: "2".repeat(64), md5: "3".repeat(32) },
              {
                name: "demo-1.2.0.pom",
                type: "pom",
                sha1: "4".repeat(40),
                originalDeploymentRepo: "libs-release-local",
                path: "org/acme/demo/1.2.0/demo-1.2.0.pom",
              },
            ],
            dependencies: [
              { id: "com.example:lib:2.0", type: "jar", scopes: ["compile"], sha1: "5".repeat(40) },
              { id: "org.junit:junit:5.10", type: "jar", scopes: ["test"], sha1: "6".repeat(40) },
            ],
          },
          { id: "org.acme:docs:1.2.0", type: "maven", artifacts: [], dependencies: [] },
        ],
        properties: { "buildInfo.env.JAVA_HOME": "/opt/java/21", "buildInfo.env.CI": "true", "os.name": "Linux", "java.version": "21.0.4" },
        vcs: [{ revision: "a1b2c3d4e5f6", url: "https://git.example.test/acme/demo.git", branch: "main", message: "Release 1.2.0" }],
        issues: {
          tracker: { name: "Tracker", version: "9" },
          affectedIssues: [
            { key: "ACME-12", url: "https://issues.example.test/ACME-12", summary: "Faster startup", aggregated: false },
            { key: "ACME-9", summary: "Fix login", aggregated: true },
          ],
        },
      }),
      run("arsenal-backend", "41", "2026-11-19T09:30:00.000Z", {
        modules: [
          {
            id: "org.acme:demo:1.1.0",
            type: "maven",
            artifacts: [{ name: "demo-1.1.0.jar", type: "jar", sha1: "7".repeat(40) }],
            dependencies: [{ id: "com.example:lib:1.9", type: "jar", scopes: ["compile"], sha1: "8".repeat(40) }],
          },
        ],
        properties: { "buildInfo.env.JAVA_HOME": "/opt/java/17", "os.name": "Linux" },
        vcsRevision: "f0e1d2c3",
      }),
      run("arsenal-backend", "40", "2026-11-18T09:30:00.000Z", { agent: undefined, url: "not a link" }),
    ],
  },
  { name: "arsenal-web", projectKey: "beta", runs: [run("arsenal-web", "7", "2026-11-19T15:00:00.000Z")] },
  {
    name: "nightly",
    runs: [run("nightly", "2026.11.21", "2026-11-21T02:00:00.000Z"), run("nightly", "2026.11.20", "2026-11-20T02:00:00.000Z")],
  },
];

/** Name, last start and project of each build (search and AQL mocks). */
export const mockBuilds: { name: string; lastStarted: string; projectKey?: string }[] = mockBuildData.map((b) => ({
  name: b.name,
  lastStarted: b.runs[0].started ?? "",
  projectKey: b.projectKey,
}));

export const mockReleaseBundles: ReleaseBundleName[] = [
  { release_bundle_name: "arsenal-release", project_key: "alpha", repository_key: "alpha-release-bundles-v2", release_bundle_version_latest: "1.2.0" },
  { release_bundle_name: "platform", project_key: "default", repository_key: "release-bundles-v2", release_bundle_version_latest: "7.0.1" },
];

/** Release bundles received from another site (task 8.1); the latest version comes from `/latest`. */
export const mockReceivedBundles: ReleaseBundleName[] = [
  { release_bundle_name: "partner-sdk", project_key: "default", repository_key: "release-bundles-v2" },
];

const rec = (
  bundle: string,
  version: string,
  status: string,
  created: string,
  extra: Partial<ReleaseBundleRecord> = {},
): ReleaseBundleRecord => ({
  release_bundle_name: bundle,
  release_bundle_version: version,
  status,
  created,
  created_by: "admin",
  repository_key: bundle === "arsenal-release" ? "alpha-release-bundles-v2" : "release-bundles-v2",
  ...extra,
});

/** Versions of each release bundle, newest first (task 8.1). */
export const mockBundleVersions: Record<string, ReleaseBundleRecord[]> = {
  "arsenal-release": [
    rec("arsenal-release", "1.2.0", "COMPLETED", "2026-11-20T10:00:00.000Z", { current_stage: "QA", tag: "candidate", last_activity_time: "2026-11-21T09:30:00.000Z" }),
    rec("arsenal-release", "1.1.0", "COMPLETED", "2026-11-10T10:00:00.000Z", { current_stage: "PROD", tag: "stable", last_activity_time: "2026-11-12T08:00:00.000Z" }),
    rec("arsenal-release", "1.1.0-rc.1", "FAILED", "2026-11-09T10:00:00.000Z"),
  ],
  platform: [
    rec("platform", "7.0.1", "PROCESSING", "2026-11-21T12:00:00.000Z"),
    rec("platform", "7.0.0", "COMPLETED", "2026-11-01T12:00:00.000Z", { current_stage: "DEV", last_activity_time: "2026-11-02T12:00:00.000Z" }),
  ],
  "partner-sdk": [rec("partner-sdk", "3.1.0", "COMPLETED", "2026-10-15T08:00:00.000Z", { current_stage: "PROD" })],
};

/** Key of a release bundle version in the mock maps. */
export const versionKey = (name: string, version: string) => `${name}/${version}`;

const jar = (path: string, extra: Partial<ReleaseBundleArtifact> = {}): ReleaseBundleArtifact => ({
  path,
  repository_key: path.split("/")[0],
  sha256: `${path.length.toString(16).padStart(4, "0")}${"ab".repeat(30)}`,
  size: 2048,
  ...extra,
});

/** Detail of release bundle versions (task 8.3): creation spec, properties and files. */
export const mockBundleDetails: Record<string, Partial<ReleaseBundleVersion>> = {
  [versionKey("arsenal-release", "1.2.0")]: {
    origin: "created",
    source_type: "builds",
    source: { builds: [{ build_name: "arsenal-ci", build_number: "42", include_dependencies: false }] },
    properties: { owner: ["release-team"], ticket: ["REL-12", "REL-14"] },
    artifacts: [
      jar("libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar", {
        package_type: "maven",
        package_name: "org.acme:demo",
        package_version: "1.2.0",
        source_build: { name: "arsenal-ci", number: "42" },
        evidence_count: 2,
        evidence_verified: true,
      }),
      jar("libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.pom", {
        package_type: "maven",
        package_name: "org.acme:demo",
        package_version: "1.2.0",
        source_build: { name: "arsenal-ci", number: "42" },
      }),
      jar("docker-local/arsenal/web/1.2.0/manifest.json", {
        package_type: "docker",
        package_name: "arsenal/web",
        package_version: "1.2.0",
        source_build: { name: "arsenal-ci", number: "42" },
        evidence_count: 1,
        evidence_verified: false,
      }),
      jar("generic-local/notes/release-notes.txt"),
    ],
  },
  [versionKey("arsenal-release", "1.1.0")]: {
    origin: "created",
    source_type: "release_bundles",
    source: { release_bundles: [{ release_bundle_name: "platform", release_bundle_version: "7.0.0" }] },
    properties: {},
    artifacts: [
      jar("release-bundles-v2/platform/7.0.0/core.tgz", {
        package_type: "npm",
        package_name: "core",
        package_version: "7.0.0",
        source_release_bundle: { name: "platform", version: "7.0.0" },
      }),
    ],
  },
  [versionKey("partner-sdk", "3.1.0")]: { origin: "received", properties: { partner: ["acme"] } },
};

/** Files of received versions (`/received/{name}/{version}/artifacts`). */
export const mockReceivedArtifacts: Record<string, ReleaseBundleArtifact[]> = {
  [versionKey("partner-sdk", "3.1.0")]: [
    jar("release-bundles-v2/partner-sdk/3.1.0/sdk-3.1.0.whl", { package_type: "pypi", package_name: "partner-sdk", package_version: "3.1.0", evidence_count: 1, evidence_verified: true }),
  ],
};

/** Promotable stages of the global lifecycle (key `""`) and of projects with their own (task 8.4). */
export const mockLifecycles: Record<string, string[]> = {
  "": ["DEV", "QA", "PROD"],
  alpha: ["DEV", "QA", "alpha-UAT", "PROD"],
};

/** Stages (task 8.6): global ones and each project's own; `PROD` is the reserved release stage. */
export const mockStages: Stage[] = [
  { name: "PR", scope: "global", category: "code", repositories: [] },
  { name: "DEV", scope: "global", category: "promote", repositories: ["libs-release-local", "docker-local"] },
  { name: "QA", scope: "global", category: "promote", repositories: [] },
  { name: "SANDBOX", scope: "global", category: "promote", repositories: ["helm-local"] },
  { name: "PROD", scope: "global", category: "promote", repositories: [] },
  { name: "alpha-UAT", scope: "project", project_key: "alpha", category: "promote", repositories: ["libs-federated"] },
  { name: "alpha-PERF", scope: "project", project_key: "alpha", category: "promote", repositories: [] },
];

/** Promotions of release bundle versions, oldest first. */
export const mockPromotions: Record<string, PromotionRecord[]> = {
  [versionKey("arsenal-release", "1.2.0")]: [
    {
      release_bundle_name: "arsenal-release",
      release_bundle_version: "1.2.0",
      environment: "DEV",
      status: "COMPLETED",
      created: "2026-11-20T12:00:00.000Z",
      created_by: "admin",
      type: "PROMOTION",
    },
    {
      release_bundle_name: "arsenal-release",
      release_bundle_version: "1.2.0",
      environment: "QA",
      source_environment: "DEV",
      status: "COMPLETED",
      created: "2026-11-21T09:30:00.000Z",
      created_by: "dev",
      type: "PROMOTION",
      comment: "Ready for QA",
      evaluations: [
        { name: "unit-tests-passed", decision: "PASS" },
        { name: "no-critical-findings", decision: "PASS", message: "0 critical findings" },
      ],
      evidence_id: "ev-qa-120",
    },
  ],
  [versionKey("arsenal-release", "1.1.0")]: [
    {
      release_bundle_name: "arsenal-release",
      release_bundle_version: "1.1.0",
      environment: "PROD",
      source_environment: "QA",
      status: "COMPLETED",
      created: "2026-11-12T08:00:00.000Z",
      created_by: "admin",
      type: "PROMOTION",
    },
  ],
};

/** Download statistics (`?stats`), keyed `<repo>/<path>`; other files have none yet. */
export const mockStats: Record<string, StorageStats> = {
  "libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar": {
    downloadCount: 42,
    lastDownloaded: Date.parse("2026-11-20T12:00:00.000Z"),
    lastDownloadedBy: "dev",
  },
};

/** Permission targets with their principals (for the v2 users/groups views). */
type MockTarget = {
  name: string;
  repositories: string[];
  include?: string[];
  exclude?: string[];
  users: Record<string, string[]>;
  groups: Record<string, string[]>;
};
export const mockTargets: MockTarget[] = [
  {
    name: "release-admins",
    repositories: ["libs-release-local"],
    users: { admin: ["read", "write", "annotate", "delete", "manage"] },
    groups: {},
  },
  { name: "readers", repositories: ["ANY"], users: {}, groups: { readers: ["read"] } },
  {
    name: "acme-deployers",
    repositories: ["ANY LOCAL"],
    include: ["org/acme/**"],
    users: { dev: ["read", "write"] },
    groups: {},
  },
  { name: "npm-cache", repositories: ["npm-remote"], users: { dev: ["read"] }, groups: {} },
  { name: "ci-deploy", repositories: ["libs-release-local", "libs-snapshot-local"], users: {}, groups: { deployers: ["read", "write", "delete"] } },
];
export const mockGroupMembers: Record<string, string[]> = { readers: ["admin", "dev"] };

/** The same targets as `/access/api/v2/permissions/{name}` documents (task 5.3), plus a build permission. */
export const mockAccessPermissions: AccessPermission[] = [
  ...mockTargets.map((t) => ({
    name: t.name,
    resources: {
      artifact: {
        actions: {
          users: Object.fromEntries(Object.entries(t.users).map(([n, a]) => [n, a.map((x) => x.toUpperCase())])),
          groups: Object.fromEntries(Object.entries(t.groups).map(([n, a]) => [n, a.map((x) => x.toUpperCase())])),
        },
        targets: Object.fromEntries(t.repositories.map((k) => [k, { include_patterns: t.include ?? ["**"], exclude_patterns: t.exclude ?? [] }])),
      },
    },
  })),
  {
    name: "build-publishers",
    resources: {
      build: {
        actions: { users: { "ci-bot": ["READ", "WRITE"] }, groups: { deployers: ["READ"] } },
        targets: { "artifactory-build-info": { include_patterns: ["acme-*/**"], exclude_patterns: [] } },
      },
    },
  },
];

/** A principal's view of the targets (REQ-SECURITY-025). */
export function mockPrincipalPermissions(kind: "users" | "groups", name: string): PrincipalPermission[] | undefined {
  const groups = kind === "users" ? Object.keys(mockGroupMembers).filter((g) => mockGroupMembers[g].includes(name)) : [name];
  // Group existence is checked by the handler against the administration state (task 5.2).
  const known = kind === "users" ? ["admin", "dev", "anonymous"].includes(name) : true;
  if (!known) return undefined;
  return mockTargets.flatMap((t) => {
    const actions = new Set([...(kind === "users" ? (t.users[name] ?? []) : []), ...groups.flatMap((g) => t.groups[g] ?? [])]);
    if (actions.size === 0) return [];
    return [
      {
        name: t.name,
        repo: {
          actions: [...actions],
          repositories: t.repositories,
          "include-patterns": t.include ?? ["**"],
          "exclude-patterns": t.exclude ?? [],
        },
      },
    ];
  });
}

/** Artifacts of each build's latest run (`<repo>/<path>`). */
export const mockBuildArtifacts: Record<string, string[]> = {
  "arsenal-backend": ["libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar"],
  nightly: ["libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar", "pypi-local/requests/2.32.0/requests-2.32.0.tar.gz"],
};

/** Properties of stored items, keyed `<repo>/<path>` (folders without a trailing slash). */
export const mockProperties: Record<string, Record<string, string[]>> = {
  "libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar": {
    "build.name": ["arsenal-backend"],
    "build.number": ["42"],
    "build.timestamp": ["1763631000000"],
    "build.url": ["https://ci.example.test/arsenal-backend/runs/42"],
    "qa.status": ["approved", "smoke"],
  },
  "libs-release-local/com": { owner: ["team-a"] },
  "docker-local/app/1.0/manifest.json": {
    "docker.repoName": ["app"],
    "docker.manifest": ["1.0"],
    "docker.manifest.digest": [DOCKER.manifestDigest],
    "docker.manifest.type": ["application/vnd.oci.image.manifest.v1+json"],
    "docker.os": ["linux"],
    "docker.architecture": ["amd64"],
    "docker.label.maintainer": ["team-a"],
    "docker.label.org.opencontainers.image.version": ["1.0"],
  },
  "docker-local/app/multi/list.manifest.json": {
    "docker.repoName": ["app"],
    "docker.manifest": ["multi"],
    "docker.manifest.digest": [DOCKER.listDigest],
    "docker.manifest.type": ["application/vnd.oci.image.index.v1+json"],
  },
  [`docker-local/app/${DOCKER.amd64}/manifest.json`]: {
    "docker.repoName": ["app"],
    "docker.manifest.digest": [DOCKER.amd64],
    "docker.os": ["linux"],
    "docker.architecture": ["amd64"],
  },
  "pypi-local/requests/2.32.0/requests-2.32.0-py3-none-any.whl": {
    "pypi.name": ["requests"],
    "pypi.version": ["2.32.0"],
    "pypi.summary": ["Python HTTP for Humans."],
  },
  "debian-local/pool/hello_1.0_amd64.deb": {
    "deb.name": ["hello"],
    "deb.version": ["1.0"],
    "deb.architecture": ["amd64"],
    "deb.distribution": ["stable", "testing"],
    "deb.component": ["main"],
    "deb.maintainer": ["Team A <team-a@example.org>"],
  },
  "debian-local/pool/broken_0.1_amd64.deb": {
    "deb.index.failure": ["Missing control file in package archive"],
  },
  "helm-local/demo-0.3.0.tgz": {
    "chart.name": ["demo"],
    "helm.name": ["demo"],
    "helm.version": ["0.3.0"],
    "helm.appVersion": ["1.4.2"],
    "helm.description": ["A demo chart"],
  },
  "cran-local/src/contrib/mypkg_1.0.tar.gz": {
    "cran.name": ["mypkg"],
    "cran.version": ["1.0"],
    "cran.depends": ["R (>= 4.1)"],
  },
};

/**
 * Federation monitoring (task 3.6): what the federation status endpoints
 * report per federated repository. Monitoring knows every federated
 * repository of the site, so it lists more than the configs in `mockRepos`.
 */
export const mockFederationStates = [
  {
    repoKey: "libs-federated",
    packageType: "generic",
    status: "LAGGING",
    lagMs: 95_000,
    lastEventTime: "2026-11-20T09:30:00Z",
    priority: "STANDARD",
    projectKey: "alpha",
    metadataStatus: "LAGGING",
    members: [
      { url: "https://arsenal.example.test/artifactory/libs-federated", worstOutgoingStatus: "HEALTHY" },
      { url: "https://arsenal-eu.example.test/artifactory/libs-federated", worstOutgoingStatus: "LAGGING" },
      { url: "https://arsenal-us.example.test/artifactory/libs-federated", worstOutgoingStatus: "FAILING" },
    ],
    connections: [
      { id: "c1", source: "https://arsenal.example.test/artifactory/libs-federated", target: "https://arsenal-eu.example.test/artifactory/libs-federated", status: "LAGGING", latencyMs: 95_000, queuedEvents: 42, lastEventTime: "2026-11-20T09:30:00Z" },
      { id: "c2", source: "https://arsenal.example.test/artifactory/libs-federated", target: "https://arsenal-us.example.test/artifactory/libs-federated", status: "FAILING", latencyMs: 3_600_000, queuedEvents: 310, lastEventTime: "2026-11-20T08:00:00Z", error: "Connection refused" },
      { id: "c3", source: "https://arsenal-eu.example.test/artifactory/libs-federated", target: "https://arsenal.example.test/artifactory/libs-federated", status: "HEALTHY", latencyMs: 1_200, queuedEvents: 0, lastEventTime: "2026-11-20T09:31:00Z" },
    ],
    binaryTasksInProgress: 4,
    failures: [
      { id: "f1", path: "org/acme/app/1.0/app-1.0.jar", memberUrl: "https://arsenal-us.example.test/artifactory/libs-federated", error: "Connection refused", failedAt: "2026-11-20T08:05:00Z", attempts: 3 },
      { id: "f2", path: "org/acme/app/1.1/app-1.1.jar", memberUrl: "https://arsenal-us.example.test/artifactory/libs-federated", error: "Read timed out", failedAt: "2026-11-20T08:10:00Z", attempts: 1 },
    ],
  },
  {
    repoKey: "docker-federated",
    packageType: "docker",
    status: "HEALTHY",
    lagMs: 800,
    lastEventTime: "2026-11-20T09:31:00Z",
    priority: "HIGH",
    projectKey: "alpha",
    metadataStatus: "HEALTHY",
    members: [
      { url: "https://arsenal.example.test/artifactory/docker-federated", worstOutgoingStatus: "HEALTHY" },
      { url: "https://arsenal-eu.example.test/artifactory/docker-federated", worstOutgoingStatus: "HEALTHY" },
    ],
    connections: [
      { id: "c1", source: "https://arsenal.example.test/artifactory/docker-federated", target: "https://arsenal-eu.example.test/artifactory/docker-federated", status: "HEALTHY", latencyMs: 800, queuedEvents: 0, lastEventTime: "2026-11-20T09:31:00Z" },
    ],
    binaryTasksInProgress: 0,
    failures: [],
  },
  {
    repoKey: "npm-federated",
    packageType: "npm",
    status: "FAILING",
    lagMs: 7_200_000,
    lastEventTime: "2026-11-20T07:30:00Z",
    priority: "STANDARD",
    projectKey: "beta",
    metadataStatus: "FAILING",
    members: [
      { url: "https://arsenal.example.test/artifactory/npm-federated", worstOutgoingStatus: "FAILING" },
      { url: "https://arsenal-us.example.test/artifactory/npm-federated", worstOutgoingStatus: "FAILING" },
    ],
    connections: [
      { id: "c1", source: "https://arsenal.example.test/artifactory/npm-federated", target: "https://arsenal-us.example.test/artifactory/npm-federated", status: "FAILING", latencyMs: 7_200_000, queuedEvents: 1200, lastEventTime: "2026-11-20T07:30:00Z", error: "Connection refused" },
    ],
    binaryTasksInProgress: 0,
    failures: [{ id: "f1", path: "left-pad/-/left-pad-1.3.0.tgz", memberUrl: "https://arsenal-us.example.test/artifactory/npm-federated", error: "Connection refused", failedAt: "2026-11-20T07:31:00Z", attempts: 5 }],
  },
  {
    repoKey: "helm-federated",
    packageType: "helm",
    status: "PAUSED",
    lastEventTime: "2026-11-18T12:00:00Z",
    priority: "STANDARD",
    metadataStatus: "PAUSED",
    members: [
      { url: "https://arsenal.example.test/artifactory/helm-federated", worstOutgoingStatus: "PAUSED" },
      { url: "https://arsenal-eu.example.test/artifactory/helm-federated", worstOutgoingStatus: "PAUSED" },
    ],
    connections: [],
    binaryTasksInProgress: 0,
    failures: [],
  },
];

/** `GET /artifactory/api/federation/state`: one row per remote deployment (the legacy view). */
export const mockFederationDeployments = [
  { url: "https://arsenal-eu.example.test", status: "LAGGING", binariesToFetch: 46, fetchFailures: 0, mostDelayedLagMs: 95_000 },
  { url: "https://arsenal-us.example.test", status: "FAILING", binariesToFetch: 1512, fetchFailures: 3, mostDelayedLagMs: 7_200_000 },
];

/** Last runs per repository (`GET /artifactory/api/replication/{key}`). */
export const mockReplicationStatus: Record<string, ReplicationStatus> = {
  "libs-release-local": {
    status: "ok",
    lastCompleted: "2026-11-21T02:00:41Z",
    targets: [{ url: "https://arsenal-dr.example.test/artifactory/libs-release-local", repoKey: "libs-release-local", status: "ok", lastCompleted: "2026-11-21T02:00:41Z" }],
  },
  "debian-local": {
    status: "failure",
    lastCompleted: "2026-11-20T01:31:05Z",
    targets: [
      { url: "https://arsenal-dr.example.test/artifactory/debian-local", repoKey: "debian-local", status: "ok", lastCompleted: "2026-11-20T01:31:05Z" },
      { url: "https://arsenal-us.example.test/artifactory/debian-mirror", repoKey: "debian-mirror", status: "failure", lastCompleted: "2026-11-18T01:30:59Z" },
    ],
  },
  "npm-remote": { status: "ok", lastCompleted: "2026-11-21T06:00:12Z" },
};

// --- system configuration sections (task 3.8) ---

const integ = "SNAPSHOT";
const fileInteg = "SNAPSHOT|(?:(?:[0-9]{8}.[0-9]{6})-(?:[0-9]+))";
/** `<repoLayouts>` of the descriptor. */
export const mockLayouts: RepoLayout[] = [
  {
    name: "maven-2-default",
    artifactPathPattern: "[orgPath]/[module]/[baseRev](-[folderItegRev])/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]",
    distinctiveDescriptorPathPattern: true,
    descriptorPathPattern: "[orgPath]/[module]/[baseRev](-[folderItegRev])/[module]-[baseRev](-[fileItegRev])(-[classifier]).pom",
    folderIntegrationRevisionRegExp: integ,
    fileIntegrationRevisionRegExp: fileInteg,
  },
  {
    name: "gradle-default",
    artifactPathPattern: "[org]/[module]/[baseRev](-[folderItegRev])/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]",
    distinctiveDescriptorPathPattern: true,
    descriptorPathPattern: "[org]/[module]/ivy-[baseRev](-[fileItegRev]).xml",
    folderIntegrationRevisionRegExp: "\\d{14}",
    fileIntegrationRevisionRegExp: "\\d{14}",
  },
  {
    name: "npm-default",
    artifactPathPattern: "[orgPath]/[module]/[module]-[baseRev](-[fileItegRev]).tgz",
    distinctiveDescriptorPathPattern: false,
    descriptorPathPattern: "",
    folderIntegrationRevisionRegExp: ".*",
    fileIntegrationRevisionRegExp: ".*",
  },
  {
    name: "simple-default",
    artifactPathPattern: "[orgPath]/[module]/[module]-[baseRev].[ext]",
    distinctiveDescriptorPathPattern: false,
    descriptorPathPattern: "",
    folderIntegrationRevisionRegExp: ".*",
    fileIntegrationRevisionRegExp: ".*",
  },
  {
    name: "team-builds",
    artifactPathPattern: "[org]/[module]/[baseRev]/[module]-[baseRev](-[fileItegRev])(-[platform<linux|windows|macos>]).[ext]",
    distinctiveDescriptorPathPattern: false,
    descriptorPathPattern: "",
    folderIntegrationRevisionRegExp: "nightly",
    fileIntegrationRevisionRegExp: "[0-9]{8}",
  },
];

/** `<propertySets>` of the descriptor. */
export const mockPropertySets: PropertySet[] = [
  {
    name: "release",
    visible: true,
    properties: [
      {
        name: "status",
        closedPredefinedValues: true,
        multipleChoice: false,
        predefinedValues: [
          { value: "dev", defaultValue: true },
          { value: "rc", defaultValue: false },
          { value: "released", defaultValue: false },
        ],
      },
      {
        name: "channel",
        closedPredefinedValues: true,
        multipleChoice: true,
        predefinedValues: [
          { value: "stable", defaultValue: true },
          { value: "beta", defaultValue: false },
        ],
      },
    ],
  },
  { name: "ownership", visible: false, properties: [{ name: "team", closedPredefinedValues: false, multipleChoice: false, predefinedValues: [] }] },
];

/** `<indexer>` of the descriptor. */
export const mockIndexer: MavenIndexer = { enabled: true, cronExp: "0 23 5 * * ?", includedRepositories: ["libs-release-local"] };

/** `<packageSettings>` of the descriptor. */
export const mockPackageSettings: PackageSettings = { rpm: { weakDependencies: false, sha256Repomd: true } };

/** Background tasks (`GET /artifactory/api/tasks`, task 3.9): an import half way and an unrelated job. */
export const mockTasks: SystemTask[] = [
  {
    id: "task-import-1",
    type: "RepositoryImportJob",
    state: "running",
    description: "Import of /data/import/helm into helm-local",
    started: "2026-11-21T09:10:00Z",
    progress: 60,
  },
  { id: "task-gc-1", type: "GarbageCollectorJob", state: "running", description: "Garbage collection", started: "2026-11-21T09:00:00Z" },
];

/** Users of `GET /access/api/v2/users/{name}` (task 5.1). */
export const mockUsers: AccessUser[] = [
  { username: "admin", email: "admin@arsenal.local", admin: true, realm: "internal", status: "enabled", groups: ["readers"], disable_ui_access: false, internal_password_disabled: false },
  { username: "dev", email: "dev@example.test", admin: false, realm: "internal", status: "enabled", groups: ["readers", "developers"], disable_ui_access: false, internal_password_disabled: false },
  { username: "ci-bot", email: "ci@example.test", admin: false, realm: "internal", status: "enabled", groups: ["deployers"], disable_ui_access: true, internal_password_disabled: false },
  { username: "jan.jansen", email: "jan@voorbeeld.test", admin: false, realm: "saml", status: "password_expired", groups: [], disable_ui_access: false, internal_password_disabled: true },
  { username: "olga", email: "olga@example.test", admin: false, realm: "internal", status: "disabled", groups: ["readers"], disable_ui_access: false, internal_password_disabled: false },
];
/** `GET /artifactory/api/security/lockedUsers`. */
export const mockLockedUsers = ["dev"];

/** Groups of `GET /access/api/v2/groups/{name}` (task 5.2). */
export const mockGroups: AccessGroup[] = [
  { name: "readers", description: "Read access to every repository", auto_join: true, admin_privileges: false, realm: "internal", members: ["admin", "dev", "olga"] },
  { name: "developers", description: "Application developers", auto_join: false, admin_privileges: false, realm: "internal", members: ["dev"] },
  { name: "deployers", description: "Build servers that publish releases", auto_join: false, admin_privileges: false, realm: "internal", members: ["ci-bot"] },
  { name: "platform-admins", description: "", auto_join: false, admin_privileges: true, realm: "internal", members: [] },
  { name: "ops-team", description: "Operations, synchronised from the directory", auto_join: false, admin_privileges: false, realm: "ldap", external_id: "cn=ops,ou=groups,dc=example,dc=test", members: ["jan.jansen"] },
];

/** Global roles (task 5.6): two predefined, one custom. */
export const mockRoles: GlobalRole[] = [
  {
    name: "Developer",
    description: "Builds and publishes packages",
    type: "PREDEFINED",
    environments: ["DEV"],
    actions: ["READ_REPOSITORY", "ANNOTATE_REPOSITORY", "DEPLOY_CACHE_REPOSITORY", "READ_BUILD", "DEPLOY_BUILD", "READ_RELEASE_BUNDLE"],
  },
  { name: "Viewer", type: "PREDEFINED", environments: ["DEV", "PROD"], actions: ["READ_REPOSITORY", "READ_BUILD", "READ_RELEASE_BUNDLE"] },
  {
    name: "Release manager",
    description: "Promotes release bundles to production",
    type: "CUSTOM_GLOBAL",
    environments: ["PROD"],
    actions: ["READ_RELEASE_BUNDLE", "CREATE_RELEASE_BUNDLE", "DISTRIBUTE_RELEASE_BUNDLE", "TRIGGER_PIPELINE"],
  },
];

/** Environments (task 6.4): the global list in its order and each project's own. */
export const mockEnvironments: string[] = ["DEV", "STAGING", "PROD"];
export const mockProjectEnvironments: Record<string, string[]> = { alpha: ["alpha-QA", "alpha-UAT"] };
/** Environments the mock refuses to delete because repositories use them. */
export const mockEnvironmentsInUse = ["PROD"];

/**
 * Evidence (task 8.7). `entity` attaches a record to a build run
 * (`build`, `<name>:<number>`) or a release bundle version
 * (`release-bundle`, `<name>:<version>`); `subject.repo_path` to a file;
 * `package` makes it findable by the search call.
 */
export type MockEvidence = EvidenceDetail & {
  entity?: { type: "build" | "release-bundle"; id: string };
  package?: { type: string; name: string; version: string; repo: string };
};

const statement = (subject: string, predicateType: string, predicate: unknown) => ({
  _type: "https://in-toto.io/Statement/v1",
  subject: [{ name: subject, digest: { sha256: "c3ab8ff13720e8ad9047dd39466b3c8974e592c2fa383d4a3960714caef0c4f2" } }],
  predicateType,
  predicate,
});

/** An SBOM long enough (over 3000 lines) to be offered as a download only. */
const bigSbom = () => ({
  bomFormat: "CycloneDX",
  specVersion: "1.6",
  components: Array.from({ length: 800 }, (_, i) => ({ type: "library", name: `dep-${i}`, version: `1.${i}.0` })),
});

const evidenceRecord = (
  id: string,
  predicateType: string,
  predicate: unknown,
  extra: Partial<MockEvidence> & { subjectName: string },
): MockEvidence => {
  const { subjectName, ...rest } = extra;
  return {
    id,
    name: id,
    predicate_type: predicateType,
    created_at: "2026-11-20T10:00:00.000Z",
    created_by: "ci-bot",
    verified: true,
    signing_key: { alias: "release-gpg", algorithm: "ECDSA P-256", fingerprint: "9F:3A:11:7C" },
    signature: { key_id: "9F:3A:11:7C", algorithm: "ECDSA P-256", signed_at: "2026-11-20T10:00:00.000Z" },
    predicate,
    spec: statement(subjectName, predicateType, predicate),
    ...rest,
  };
};

export const mockEvidence: MockEvidence[] = [
  evidenceRecord(
    "ev-prov-demo",
    "https://slsa.dev/provenance/v1",
    { buildDefinition: { buildType: "https://ci.example.test/build/v1" }, runDetails: { builder: { id: "https://ci.example.test/runner" } } },
    {
      subjectName: "demo-1.2.0.jar",
      subject: { repo_path: "libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar" },
      created_at: "2026-11-20T09:40:00.000Z",
      package: { type: "maven", name: "org.acme:demo", version: "1.2.0", repo: "libs-release-local" },
    },
  ),
  evidenceRecord("ev-sbom-demo", "https://cyclonedx.org/bom/v1.6", bigSbom(), {
    subjectName: "demo-1.2.0.jar",
    predicate_slug: "sbom",
    subject: { repo_path: "libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar" },
    created_at: "2026-11-20T09:45:00.000Z",
    package: { type: "maven", name: "org.acme:demo", version: "1.2.0", repo: "libs-release-local" },
  }),
  evidenceRecord(
    "ev-gh-web",
    "https://github.com/attestations/workflow/v1",
    { workflow: { ref: "refs/heads/main", repository: "example/web" } },
    { subjectName: "manifest.json", subject: { repo_path: "docker-local/arsenal/web/1.2.0/manifest.json" }, verified: false, created_by: "gh-actions" },
  ),
  evidenceRecord(
    "ev-tests-42",
    "https://in-toto.io/attestation/test-result/v0.1",
    { result: "PASSED", passedTests: ["unit", "integration"], failedTests: [] },
    { subjectName: "arsenal-backend #42", entity: { type: "build", id: "arsenal-backend:42" }, subject: { entity: "arsenal-backend #42" }, created_at: "2026-11-20T09:50:00.000Z" },
  ),
  evidenceRecord(
    "ev-qa-120",
    "https://example.test/approval/v1",
    { approved: true, stage: "QA", approver: "qa-lead" },
    {
      subjectName: "arsenal-release 1.2.0",
      predicate_slug: "qa-approval",
      entity: { type: "release-bundle", id: "arsenal-release:1.2.0" },
      subject: { entity: "arsenal-release 1.2.0" },
      created_by: "qa-lead",
      created_at: "2026-11-21T08:00:00.000Z",
    },
  ),
  evidenceRecord(
    "ev-sdk-whl",
    "https://slsa.dev/provenance/v1",
    { buildDefinition: { buildType: "https://partner.example.test/build" } },
    { subjectName: "sdk-3.1.0.whl", subject: { repo_path: "release-bundles-v2/partner-sdk/3.1.0/sdk-3.1.0.whl" }, created_by: "partner-ci" },
  ),
];

/** General settings of the descriptor (task 9.1). */
export const mockGeneral = {
  serverName: "arsenal-eu-1",
  dateFormat: "dd-MM-yy HH:mm:ss z",
  fileUploadMaxSizeMb: 100,
  offlineMode: false,
  logo: "",
  folderDownload: { enabled: true, enabledForAnonymous: false, maxDownloadSizeMb: 1024, maxFiles: 5000, maxConcurrentRequests: 10 },
  trashcan: { allowPermDeletes: false, retentionPeriodDays: 14 },
  systemMessage: { enabled: false, title: "", titleColor: "#429F46", message: "", showOnAllPages: false },
  loginMessage: { enabled: false, message: "" },
};

/** `<proxies>` of the descriptor (task 9.3); `password` is what the mock stores. */
/** `<mailServer>` of the descriptor (task 9.5); `password` is the stored value (shown encrypted). */
export const mockMail = {
  enabled: true,
  host: "smtp.example.test",
  port: 587,
  username: "arsenal-mailer",
  password: "mail-secret",
  from: "arsenal@example.test",
  subjectPrefix: "[Arsenal]",
  artifactoryUrl: "",
  tls: true,
  ssl: false,
};

export const mockProxies: { key: string; host: string; port: number; username: string; password: string; ntHost: string; domain: string; redirectedToHosts: string; defaultProxy: boolean }[] = [
  { key: "corp-proxy", host: "proxy.corp.example.test", port: 3128, username: "svc-arsenal", password: "stored", ntHost: "", domain: "", redirectedToHosts: "mirror.example.test", defaultProxy: true },
  { key: "lab-proxy", host: "10.20.0.5", port: 8080, username: "", password: "", ntHost: "LAB-01", domain: "LAB", redirectedToHosts: "", defaultProxy: false },
];
