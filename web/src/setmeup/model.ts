/**
 * "Set me up": client configuration snippets per package type. Pure functions
 * so every snippet can be tested without rendering.
 */
import type { RepoClass, RepositoryConfig } from "../api";

/** Placeholder in snippets until a token is generated. */
export const TOKEN_PLACEHOLDER = "<TOKEN>";
/** Name the snippets give this server in client configuration. */
export const SERVER_ID = "arsenal";

export type SetupTab = "configure" | "resolve" | "deploy";

export type Snippet = {
  /** File name or tool the snippet is for; shown as the block's tag (not translated). */
  label: string;
  code: string;
};

/** Why a tab has no snippets. */
export type TabGap = "remoteNoDeploy" | "virtualNoDeploy" | "buildsNoResolve";

export type TabContent = { snippets: Snippet[]; gap?: TabGap };

export type RepoSetup = {
  /** Base URL without trailing slash, e.g. `https://arsenal.example.com`. */
  baseUrl: string;
  repo: string;
  /** Lower-case package type. */
  packageType: string;
  rclass: RepoClass;
  /** Where clients reach the repository (`<base>/artifactory/<repo>`, or the local member of a federation). */
  repoUrl: string;
  user: string;
  token?: string;
  /** Virtual repositories: deployments go to this local repository. */
  deployRepo?: string;
  /** Legacy `.npmrc` fragment from `GET /artifactory/api/npm/auth`. */
  npmAuth?: string;
  /** Docker: the repository's own connector port (`dockerConnector` of its config). */
  dockerConnector?: DockerConnector;
};

/**
 * `dockerConnector` of a repository config (Arsenal extension): the plain-HTTP
 * port a docker repository is served on, and the host clients reach it on when
 * that is not the UI's host.
 */
export type DockerConnector = { port: number; host?: string | null; pathEnabled?: boolean };

/** A Nexus import with neither a path nor an HTTP connector cannot be addressed on this host. */
export function dockerUnrouted(config?: object) {
  return (config as {dockerPathEnabled?: boolean} | undefined)?.dockerPathEnabled === false && !dockerConnectorOf(config);
}

/** The connector of a repository config, when it has a valid one. */
export function dockerConnectorOf(config: object | undefined): DockerConnector | undefined {
  const c = (config as { dockerConnector?: unknown } | undefined)?.dockerConnector as Partial<DockerConnector> | undefined;
  if (!c || typeof c.port !== "number" || !Number.isInteger(c.port) || c.port <= 0 || c.port > 65535) return undefined;
  return { port: c.port, host: typeof c.host === "string" && c.host.trim() ? c.host.trim() : null, pathEnabled: c.pathEnabled === true };
}

/** `host[:port]` docker clients name, and the image prefix below it. */
export function dockerRegistry(s: Pick<RepoSetup, "baseUrl" | "repo" | "repoUrl" | "dockerConnector">): {
  host: string;
  prefix: string;
  insecure: boolean;
} {
  const c = s.dockerConnector;
  if (c && !c.pathEnabled) {
    const name = c.host ?? hostnameOf(s.baseUrl);
    const host = `${name}:${c.port}`;
    return { host, prefix: host, insecure: true };
  }
  const host = hostOf(serverOfUrl(s.repoUrl, s.baseUrl));
  return { host, prefix: `${host}/${s.repo}`, insecure: false };
}

export type BuildsSetup = { baseUrl: string; user: string; token?: string; project?: string };

/** Package types that share a snippet family. */
export type Family =
  | "maven"
  | "npm"
  | "pypi"
  | "docker"
  | "helm"
  | "go"
  | "cargo"
  | "nuget"
  | "terraform"
  | "agentplugins"
  | "generic";

const FAMILIES: Record<string, Family> = {
  maven: "maven",
  gradle: "maven",
  ivy: "maven",
  sbt: "maven",
  npm: "npm",
  pypi: "pypi",
  docker: "docker",
  oci: "docker",
  helm: "helm",
  helmoci: "docker",
  go: "go",
  cargo: "cargo",
  nuget: "nuget",
  terraform: "terraform",
  agentplugins: "agentplugins",
  "agent-plugins": "agentplugins",
};

export const familyOf = (packageType: string): Family => FAMILIES[packageType.toLowerCase()] ?? "generic";

const trimSlash = (s: string) => s.replace(/\/+$/, "");

/** `<urlBase>` of the system configuration document, or undefined when it is not set. */
export function parseBaseUrl(xml: string | undefined): string | undefined {
  const m = xml?.match(/<urlBase>\s*([^<\s][^<]*?)\s*<\/urlBase>/);
  if (!m) return undefined;
  try {
    const url = new URL(m[1]);
    return url.protocol === "http:" || url.protocol === "https:" ? trimSlash(url.href) : undefined;
  } catch {
    return undefined;
  }
}

type Member = { url?: string; enabled?: boolean };

/**
 * URL clients use for a repository. A federated repository is reached through
 * its member on this server (the member whose URL starts with the base URL).
 */
export function repoUrlFor(config: Pick<RepositoryConfig, "key" | "rclass"> & { members?: unknown }, baseUrl: string): string {
  const own = `${baseUrl}/artifactory/${config.key}`;
  if (config.rclass !== "federated" || !Array.isArray(config.members)) return own;
  const local = (config.members as Member[]).find(
    (m) => typeof m.url === "string" && m.enabled !== false && m.url.toLowerCase().startsWith(`${baseUrl.toLowerCase()}/`),
  );
  return local?.url ? trimSlash(local.url) : own;
}

/** `scheme://host` → `host` (container registries and Terraform hosts name the server without a scheme). */
export const hostOf = (baseUrl: string) => {
  try {
    return new URL(baseUrl).host;
  } catch {
    return baseUrl;
  }
};

/** `scheme://host:port` → `host` (no port). */
const hostnameOf = (baseUrl: string) => {
  try {
    return new URL(baseUrl).hostname;
  } catch {
    return baseUrl;
  }
};

function serverOfUrl(repoUrl: string, baseUrl: string): string {
  const i = repoUrl.lastIndexOf("/artifactory/");
  return i > 0 ? repoUrl.slice(0, i) : baseUrl;
}

/** The repository URL's base (everything before `/artifactory/<repo>`), so API paths follow the member's server. */
function serverOf(s: RepoSetup): string {
  return serverOfUrl(s.repoUrl, s.baseUrl);
}

const api = (s: RepoSetup, kind: string) => `${serverOf(s)}/artifactory/api/${kind}/${s.repo}`;

/** CLI configuration (jf-compatible `c add`), offered for every target. */
export function cliConfig(baseUrl: string, user: string, token: string | undefined): Snippet {
  return {
    label: "CLI",
    code: `jf c add ${SERVER_ID} --url=${baseUrl} --user=${user} --access-token=${token ?? TOKEN_PLACEHOLDER} --interactive=false`,
  };
}

function maven(s: RepoSetup, tok: string, deployTo: string): Record<SetupTab, Snippet[]> {
  const url = s.repoUrl;
  const deployUrl = deployTo === s.repo ? url : `${serverOf(s)}/artifactory/${deployTo}`;
  return {
    configure: [
      {
        label: "~/.m2/settings.xml",
        code: `<settings>
  <servers>
    <server>
      <id>${s.repo}</id>
      <username>${s.user}</username>
      <password>${tok}</password>
    </server>
  </servers>
</settings>`,
      },
      { label: "~/.gradle/gradle.properties", code: `arsenalUser=${s.user}\narsenalToken=${tok}` },
    ],
    resolve: [
      {
        label: "settings.xml",
        code: `<mirrors>
  <mirror>
    <id>${s.repo}</id>
    <mirrorOf>*</mirrorOf>
    <url>${url}</url>
  </mirror>
</mirrors>`,
      },
      {
        label: "build.gradle",
        code: `repositories {
    maven {
        url = "${url}"
        credentials {
            username = arsenalUser
            password = arsenalToken
        }
    }
}`,
      },
    ],
    deploy: [
      {
        label: "pom.xml",
        code: `<distributionManagement>
  <repository>
    <id>${s.repo}</id>
    <url>${deployUrl}</url>
  </repository>
</distributionManagement>`,
      },
      { label: "Maven", code: "mvn deploy" },
      {
        label: "build.gradle",
        code: `publishing {
    repositories {
        maven {
            url = "${deployUrl}"
            credentials {
                username = arsenalUser
                password = arsenalToken
            }
        }
    }
}`,
      },
    ],
  };
}

function npm(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  const registry = `${api(s, "npm")}/`;
  const noScheme = registry.replace(/^https?:/, "");
  const configure: Snippet[] = [{ label: ".npmrc", code: `registry=${registry}\n${noScheme}:_authToken=${tok}` }];
  if (s.npmAuth?.trim()) configure.push({ label: ".npmrc (_auth)", code: `registry=${registry}\n${s.npmAuth.trim()}` });
  return {
    configure,
    resolve: [{ label: "npm", code: `npm install <package> --registry=${registry}` }],
    deploy: [{ label: "npm", code: `npm publish --registry=${registry}` }],
  };
}

function pypi(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  const base = api(s, "pypi");
  const index = `${base}/simple`;
  const withCreds = index.replace(/^(https?:\/\/)/, `$1${s.user}:${tok}@`);
  return {
    configure: [
      { label: "pip.conf", code: `[global]\nindex-url = ${withCreds}` },
      {
        label: "~/.pypirc",
        code: `[distutils]
index-servers = ${s.repo}

[${s.repo}]
repository = ${base}
username = ${s.user}
password = ${tok}`,
      },
    ],
    resolve: [{ label: "pip", code: `pip install <package> --index-url ${withCreds}` }],
    deploy: [{ label: "twine", code: `twine upload --repository ${s.repo} dist/*` }],
  };
}

function docker(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  const { host, prefix, insecure } = dockerRegistry(s);
  const image = `${prefix}/<image>:<tag>`;
  // A connector port speaks plain HTTP: the docker daemon must allow it.
  const daemon: Snippet[] = insecure
    ? [{ label: "/etc/docker/daemon.json", code: `{\n  "insecure-registries": ["${host}"]\n}` }]
    : [];
  return {
    configure: [
      ...daemon,
      { label: "docker login", code: `echo '${tok}' | docker login ${host} --username ${s.user} --password-stdin` },
    ],
    resolve: [{ label: "docker pull", code: `docker pull ${image}` }],
    deploy: [{ label: "docker push", code: `docker tag <image>:<tag> ${image}\ndocker push ${image}` }],
  };
}

function helm(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  return {
    configure: [{ label: "helm repo add", code: `helm repo add ${s.repo} ${api(s, "helm")} --username ${s.user} --password ${tok}\nhelm repo update` }],
    resolve: [{ label: "helm install", code: `helm install <release> ${s.repo}/<chart>` }],
    deploy: [{ label: "curl", code: `curl -u ${s.user}:${tok} -T <chart>-<version>.tgz "${s.repoUrl}/<chart>-<version>.tgz"` }],
  };
}

function go(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  const proxy = api(s, "go").replace(/^(https?:\/\/)/, `$1${s.user}:${tok}@`);
  return {
    configure: [{ label: "GOPROXY", code: `export GOPROXY="${proxy},direct"\nexport GONOSUMDB="<your module prefix>"` }],
    resolve: [{ label: "go", code: "go get <module>@<version>" }],
    deploy: [{ label: "CLI", code: `jf go-publish <version> --server-id=${SERVER_ID}` }],
  };
}

function cargo(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  return {
    configure: [
      {
        label: "~/.cargo/config.toml",
        code: `[registries.${s.repo}]
index = "sparse+${api(s, "cargo")}/index/"

[registry]
global-credential-providers = ["cargo:token"]`,
      },
      { label: "~/.cargo/credentials.toml", code: `[registries.${s.repo}]\ntoken = "Bearer ${tok}"` },
    ],
    resolve: [{ label: "cargo", code: `cargo add <crate> --registry ${s.repo}` }],
    deploy: [{ label: "cargo", code: `cargo publish --registry ${s.repo}` }],
  };
}

function nuget(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  const source = `${serverOf(s)}/artifactory/api/nuget/v3/${s.repo}/index.json`;
  return {
    configure: [
      {
        label: "dotnet",
        code: `dotnet nuget add source ${source} --name ${s.repo} --username ${s.user} --password ${tok} --store-password-in-clear-text`,
      },
    ],
    resolve: [{ label: "dotnet", code: `dotnet add package <package> --source ${s.repo}` }],
    deploy: [{ label: "dotnet", code: `dotnet nuget push <package>.<version>.nupkg --source ${s.repo} --api-key ${s.user}:${tok}` }],
  };
}

function terraform(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  const host = hostOf(serverOf(s));
  return {
    configure: [{ label: "~/.terraformrc", code: `credentials "${host}" {\n  token = "${tok}"\n}` }],
    resolve: [
      {
        label: "main.tf",
        code: `module "<name>" {
  source  = "${host}/${s.repo}__<namespace>/<name>/<provider>"
  version = "<version>"
}`,
      },
    ],
    deploy: [{ label: "CLI", code: `jf tf p --namespace=<namespace> --provider=<provider> --tag=<version> --repo=${s.repo}` }],
  };
}

function agentPlugins(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  const url = api(s, "agentplugins");
  return {
    configure: [
      { label: "environment", code: `export AGENT_PLUGINS_REGISTRY="${url}"\nexport AGENT_PLUGINS_TOKEN="${tok}"` },
      {
        label: "plugins.json",
        code: `{
  "registries": [
    { "name": "${s.repo}", "url": "${url}", "headers": { "Authorization": "Bearer ${tok}" } }
  ]
}`,
      },
    ],
    resolve: [{ label: "curl", code: `curl -H "Authorization: Bearer ${tok}" -O "${s.repoUrl}/<plugin>/<version>/<plugin>-<version>.zip"` }],
    deploy: [{ label: "curl", code: `curl -H "Authorization: Bearer ${tok}" -T <plugin>-<version>.zip "${s.repoUrl}/<plugin>/<version>/<plugin>-<version>.zip"` }],
  };
}

function generic(s: RepoSetup, tok: string): Record<SetupTab, Snippet[]> {
  return {
    configure: [{ label: "~/.netrc", code: `machine ${hostOf(serverOf(s))}\n  login ${s.user}\n  password ${tok}` }],
    resolve: [{ label: "curl", code: `curl -u ${s.user}:${tok} -O "${s.repoUrl}/<path>"` }],
    deploy: [{ label: "curl", code: `curl -u ${s.user}:${tok} -T <file> "${s.repoUrl}/<path>/<file>"` }],
  };
}

const BY_FAMILY: Record<Family, (s: RepoSetup, tok: string, deployTo: string) => Record<SetupTab, Snippet[]>> = {
  maven,
  npm,
  pypi,
  docker,
  helm,
  go,
  cargo,
  nuget,
  terraform,
  agentplugins: agentPlugins,
  generic,
};

/** Snippets of the three tabs for a repository. */
export function repoSnippets(s: RepoSetup): Record<SetupTab, TabContent> {
  const tok = s.token ?? TOKEN_PLACEHOLDER;
  const deployTo = s.rclass === "virtual" ? (s.deployRepo ?? s.repo) : s.repo;
  const all = BY_FAMILY[familyOf(s.packageType)](s, tok, deployTo);
  const deployGap: TabGap | undefined =
    s.rclass === "remote" ? "remoteNoDeploy" : s.rclass === "virtual" && !s.deployRepo ? "virtualNoDeploy" : undefined;
  return {
    configure: { snippets: [...all.configure, cliConfig(s.baseUrl, s.user, s.token)] },
    resolve: { snippets: all.resolve },
    deploy: deployGap ? { snippets: [], gap: deployGap } : { snippets: all.deploy },
  };
}

/** Snippets for uploading build info (optionally into a project). */
export function buildSnippets(s: BuildsSetup): Record<SetupTab, TabContent> {
  const tok = s.token ?? TOKEN_PLACEHOLDER;
  const projectFlag = s.project ? ` --project=${s.project}` : "";
  const projectQuery = s.project ? `?project=${encodeURIComponent(s.project)}` : "";
  return {
    configure: { snippets: [cliConfig(s.baseUrl, s.user, s.token)] },
    resolve: { snippets: [], gap: "buildsNoResolve" },
    deploy: {
      snippets: [
        {
          label: "CLI",
          code: `jf rt build-collect-env <build-name> <build-number>${projectFlag}\njf rt build-publish <build-name> <build-number>${projectFlag}`,
        },
        {
          label: "curl",
          code: `curl -u ${s.user}:${tok} -X PUT -H "Content-Type: application/json" \\\n  -d @build-info.json "${s.baseUrl}/artifactory/api/build${projectQuery}"`,
        },
      ],
    },
  };
}
