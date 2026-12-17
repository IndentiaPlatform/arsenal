/**
 * Where a deployed file goes, and which options the Deploy dialog offers per
 * repository. Pure, so the rules are unit-tested without rendering.
 */
import type { ItemProperties } from "../../api";
import { cleanTargetPath } from "../actions/model";
import { keyProblem, parseValues } from "../details/propertyModel";

/** Files from this size on try a checksum deploy first, like the CLI (REQ-CLI-012). */
export const CHECKSUM_DEPLOY_MIN = 10 * 1024;

/** Package types whose archives get a type-specific path in the target folder. */
export type PackageLayout = "maven" | "ansible" | "chef";

export function packageLayout(packageType: string): PackageLayout | undefined {
  const t = packageType.toLowerCase();
  return t === "maven" || t === "ansible" || t === "chef" ? t : undefined;
}

/** File types the drop zone accepts per layout (any file otherwise). */
export function acceptFor(layout: PackageLayout | undefined, bundle: boolean): Record<string, string[]> | undefined {
  if (bundle) return { "application/zip": [".zip"] };
  if (layout === "ansible" || layout === "chef") return { "application/gzip": [".tar.gz", ".tgz"] };
  return undefined;
}

/** Extension of a file name, `tar.gz` style double extensions included ("" when it has none). */
export function extensionOf(name: string): string {
  const m = /\.(tar\.(?:gz|bz2|xz)|[^./]+)$/i.exec(name);
  return m ? m[1] : "";
}

export type Gav = { groupId: string; artifactId: string; version: string; classifier: string };

/** `name-1.2.3[-classifier].ext` → artifact, version and classifier, guessed from a file name. */
export function guessGav(fileName: string): Omit<Gav, "groupId"> | undefined {
  const ext = extensionOf(fileName);
  const base = ext ? fileName.slice(0, -(ext.length + 1)) : fileName;
  const m = /^(.+?)-(\d[\w.]*?(?:-SNAPSHOT)?)(?:-([A-Za-z][\w.]*))?$/.exec(base);
  if (!m) return undefined;
  return { artifactId: m[1], version: m[2], classifier: m[3] ?? "" };
}

const GROUP = /^[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*$/;
const SEGMENT = /^[A-Za-z0-9_.+-]+$/;

export type GavProblem = "groupRequired" | "groupInvalid" | "segmentInvalid" | "unknown";

/** Problems of the coordinates typed in the dialog, before any file is chosen. */
export function gavFieldProblem(gav: Gav): GavProblem | undefined {
  if (!gav.groupId.trim()) return "groupRequired";
  if (!GROUP.test(gav.groupId.trim())) return "groupInvalid";
  for (const v of [gav.artifactId, gav.version, gav.classifier].map((s) => s.trim()).filter(Boolean)) {
    if (!SEGMENT.test(v) || v === "." || v === "..") return "segmentInvalid";
  }
  return undefined;
}

/**
 * Maven 2 path of a file: `<group as folders>/<artifact>/<version>/<artifact>-<version>[-<classifier>].<ext>`.
 * Artifact, version and classifier left blank are guessed from the file name.
 */
export function mavenPath(gav: Gav, fileName: string): { path: string; problem?: GavProblem } {
  const fieldProblem = gavFieldProblem(gav);
  if (fieldProblem) return { path: "", problem: fieldProblem };
  const guess = guessGav(fileName);
  const artifactId = gav.artifactId.trim() || guess?.artifactId;
  const version = gav.version.trim() || guess?.version;
  if (!artifactId || !version) return { path: "", problem: "unknown" };
  const classifier = gav.classifier.trim() || (gav.artifactId.trim() || gav.version.trim() ? "" : (guess?.classifier ?? ""));
  const ext = extensionOf(fileName) || "jar";
  const group = gav.groupId.trim().replace(/\./g, "/");
  return { path: `${group}/${artifactId}/${version}/${artifactId}-${version}${classifier ? `-${classifier}` : ""}.${ext}` };
}

/**
 * Type-specific folder of a package archive under the target folder:
 * Ansible collections `<namespace>-<name>-<version>.tar.gz` → `<namespace>/<name>/<version>/`,
 * Chef cookbooks `<name>-<version>.tgz` → `<name>/<version>/`. `undefined` when the name does not fit.
 */
export function archiveFolder(layout: "ansible" | "chef", fileName: string): string | undefined {
  const ext = extensionOf(fileName).toLowerCase();
  if (ext !== "tar.gz" && ext !== "tgz") return undefined;
  const base = fileName.slice(0, -(ext.length + 1));
  if (layout === "ansible") {
    const m = /^([a-z0-9_]+)-([a-z0-9_]+)-(\d[\w.+-]*)$/i.exec(base);
    return m ? `${m[1]}/${m[2]}/${m[3]}` : undefined;
  }
  const m = /^(.+?)-(\d[\w.+-]*)$/.exec(base);
  return m ? `${m[1]}/${m[2]}` : undefined;
}

/** Normalised target folder ("" = repository root): no doubled slashes, no `.`/`..` segments. */
export function cleanFolder(folder: string): { path: string; problem?: "invalid" } {
  const c = cleanTargetPath(folder);
  return c.problem === "invalid" ? { path: c.path, problem: "invalid" } : { path: c.path };
}

export type DeployMode = { kind: "plain" } | { kind: "bundle" } | { kind: "maven"; gav: Gav } | { kind: "archive"; layout: "ansible" | "chef" };

export type DeployTarget = { path: string; problem?: GavProblem | "invalid" | "notZip" };

/** Repository-relative path a dropped file is deployed to. */
export function deployPath(folder: string, fileName: string, mode: DeployMode): DeployTarget {
  const f = cleanFolder(folder);
  if (f.problem) return { path: "", problem: "invalid" };
  const join = (...parts: string[]) => parts.filter(Boolean).join("/");
  switch (mode.kind) {
    case "maven": {
      const m = mavenPath(mode.gav, fileName);
      return m.problem ? m : { path: join(f.path, m.path) };
    }
    case "archive":
      return { path: join(f.path, archiveFolder(mode.layout, fileName) ?? "", fileName) };
    case "bundle":
      return extensionOf(fileName).toLowerCase() === "zip" ? { path: join(f.path, fileName) } : { path: "", problem: "notZip" };
    default:
      return { path: join(f.path, fileName) };
  }
}

/** A jar deployed by coordinates gets a generated POM when the user asked for one. */
export const wantsPom = (path: string) => /\.jar$/i.test(path) && !/-(sources|javadoc|tests)\.jar$/i.test(path);

export type PropertyDraft = { id: number; key: string; values: string };

/** Properties typed in the dialog: blank rows ignored, the first problem reported. */
export function draftProperties(rows: PropertyDraft[]): { props: ItemProperties; problem?: { id: number; kind: "required" | "invalid" | "values" } } {
  const props: ItemProperties = {};
  for (const r of rows) {
    if (!r.key.trim() && !r.values.trim()) continue;
    const kp = keyProblem(r.key);
    if (kp) return { props, problem: { id: r.id, kind: kp } };
    const values = parseValues(r.values);
    if (values.length === 0) return { props, problem: { id: r.id, kind: "values" } };
    props[r.key.trim()] = [...new Set([...(props[r.key.trim()] ?? []), ...values])];
  }
  return { props };
}

/** Lowercase hex digest of a file, or `undefined` where the browser offers no Web Crypto. */
export async function digestHex(file: Blob, algorithm: "SHA-1" | "SHA-256"): Promise<string | undefined> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle || typeof file.arrayBuffer !== "function") return undefined;
  const buf = await subtle.digest(algorithm, await file.arrayBuffer());
  return [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
}
