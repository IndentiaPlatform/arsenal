/**
 * Pure helpers of the item details tabs: Ant-style path patterns, which
 * permission targets and virtual repositories apply to an item, checksum
 * state and Maven-style dependency declarations.
 */
import type { Checksums, PrincipalPermission, RepositoryConfig } from "../../api";
import type { RepoClassName } from "../adapter";

/** Ant-style pattern (`**`, `*`, `?`; a trailing `/` means `/**`) as a RegExp. */
export function antRegExp(pattern: string): RegExp {
  let p = pattern.trim().replace(/^\/+/, "");
  if (p.endsWith("/")) p += "**";
  let re = "";
  for (let i = 0; i < p.length; i++) {
    const c = p[i];
    if (c === "*" && p[i + 1] === "*") {
      if (p[i + 2] === "/") {
        re += "(?:.*/)?";
        i += 2;
      } else {
        re += ".*";
        i += 1;
      }
    } else if (c === "*") re += "[^/]*";
    else if (c === "?") re += "[^/]";
    else re += c.replace(/[.+^${}()|[\]\\]/g, "\\$&");
  }
  return new RegExp(`^${re}$`);
}

const splitPatterns = (v: string | string[] | undefined): string[] =>
  (Array.isArray(v) ? v : (v ?? "").split(",")).map((s) => s.trim()).filter(Boolean);

/** Include/exclude check of a repository-relative path; no includes means `**`. */
export function pathAllowed(path: string, includes?: string | string[], excludes?: string | string[]): boolean {
  const p = path.replace(/^\/+|\/+$/g, "");
  const inc = splitPatterns(includes);
  if (inc.length && !inc.some((x) => antRegExp(x).test(p))) return false;
  return !splitPatterns(excludes).some((x) => antRegExp(x).test(p));
}

/** Whether a target's repository list covers the repository (`ANY`, `ANY LOCAL`, `ANY REMOTE`). */
export function coversRepository(repositories: string[] | undefined, key: string, cls: RepoClassName): boolean {
  return (repositories ?? []).some(
    (r) =>
      r === key ||
      r === "ANY" ||
      (r === "ANY LOCAL" && (cls === "local" || cls === "federated")) ||
      (r === "ANY REMOTE" && cls === "remote"),
  );
}

export type EffectiveGrant = { target: string; actions: string[] };

/** The repository grants of a principal that apply to `<repo>/<path>`. */
export function grantsForItem(
  targets: PrincipalPermission[],
  repo: { key: string; cls: RepoClassName },
  path: string,
): EffectiveGrant[] {
  return targets
    .filter(
      (t) =>
        t.repo &&
        t.repo.actions.length > 0 &&
        coversRepository(t.repo.repositories, repo.key, repo.cls) &&
        pathAllowed(path, t.repo["include-patterns"], t.repo["exclude-patterns"]),
    )
    .map((t) => ({ target: t.name, actions: t.repo!.actions }));
}

/** Virtual repositories that aggregate `repoKey` and let `path` through. */
export function virtualsIncluding(virtuals: RepositoryConfig[], repoKey: string, path: string): string[] {
  return virtuals
    .filter((v) => (v.repositories ?? []).includes(repoKey) && pathAllowed(path, v.includesPattern, v.excludesPattern))
    .map((v) => v.key)
    .sort((a, b) => a.localeCompare(b));
}

export type ChecksumState = "match" | "mismatch" | "unknown";
const ALGOS = ["sha1", "sha256", "md5"] as const;

/** Compares the stored checksums with the ones the client sent on deploy. */
export function checksumState(actual?: Checksums, original?: Checksums): ChecksumState {
  if (!actual || !original) return "unknown";
  const compared = ALGOS.filter((a) => actual[a] && original[a]);
  if (compared.length === 0) return "unknown";
  return compared.some((a) => actual[a]!.toLowerCase() !== original[a]!.toLowerCase()) ? "mismatch" : "match";
}

export type Coordinates = { group: string; artifact: string; version: string; classifier?: string; ext: string };
const MAVEN_LIKE = new Set(["maven", "gradle", "ivy", "sbt"]);

/**
 * Maven coordinates of a file in a Maven-layout repository
 * (`<group as path>/<artifact>/<version>/<artifact>-<version>[-<classifier>].<ext>`).
 */
export function mavenCoordinates(packageType: string, path: string): Coordinates | undefined {
  if (!MAVEN_LIKE.has(packageType.toLowerCase())) return undefined;
  const segs = path.replace(/^\/+|\/+$/g, "").split("/");
  if (segs.length < 4) return undefined;
  const [file, version, artifact] = [segs.at(-1)!, segs.at(-2)!, segs.at(-3)!];
  const stem = `${artifact}-${version}`;
  if (!file.startsWith(stem)) return undefined;
  const rest = file.slice(stem.length);
  const m = /^(?:-([^.]+))?\.(.+)$/.exec(rest);
  if (!m || m[2].endsWith(".sha1") || m[2].endsWith(".md5")) return undefined;
  return { group: segs.slice(0, -3).join("."), artifact, version, classifier: m[1], ext: m[2] };
}

export type BuildTool = "maven" | "gradle" | "ivy" | "sbt";
export const BUILD_TOOLS: BuildTool[] = ["maven", "gradle", "ivy", "sbt"];

/** Dependency declaration of the coordinates for one build tool. */
export function dependencySnippet(tool: BuildTool, c: Coordinates): string {
  const typed = c.ext !== "jar";
  switch (tool) {
    case "maven":
      return [
        "<dependency>",
        `    <groupId>${c.group}</groupId>`,
        `    <artifactId>${c.artifact}</artifactId>`,
        `    <version>${c.version}</version>`,
        ...(c.classifier ? [`    <classifier>${c.classifier}</classifier>`] : []),
        ...(typed ? [`    <type>${c.ext}</type>`] : []),
        "</dependency>",
      ].join("\n");
    case "gradle":
      return `implementation '${c.group}:${c.artifact}:${c.version}${c.classifier ? `:${c.classifier}` : ""}${typed ? `@${c.ext}` : ""}'`;
    case "ivy": {
      const attrs = c.classifier || typed ? `>\n    <artifact name="${c.artifact}" type="${c.ext}" ext="${c.ext}"${c.classifier ? ` m:classifier="${c.classifier}"` : ""} />\n</dependency>` : " />";
      return `<dependency org="${c.group}" name="${c.artifact}" rev="${c.version}"${attrs}`;
    }
    case "sbt":
      return `libraryDependencies += "${c.group}" % "${c.artifact}" % "${c.version}"${c.classifier ? ` classifier "${c.classifier}"` : ""}`;
  }
}

/** Whether a build artifact download URI points at `<repo>/<path>`. */
export const sameArtifact = (downloadUri: string, repo: string, path: string) => {
  let p: string;
  try {
    p = decodeURIComponent(new URL(downloadUri, "http://x").pathname);
  } catch {
    p = downloadUri;
  }
  return p.endsWith(`/${repo}/${path.replace(/^\/+/, "")}`);
};
