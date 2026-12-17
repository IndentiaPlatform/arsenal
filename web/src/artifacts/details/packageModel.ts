/**
 * Pure helpers of the package-type info tabs: which tab a file gets, how a
 * PyPI file maps to its project and version, which properties carry a
 * format's metadata, and how a container tag's manifest, config and index
 * turn into rows.
 */
import type { ImageConfig, ImageManifest, ItemProperties, ManifestList, OciPlatform } from "../../api";

export type InfoFormat = "pypi" | "debian" | "cran" | "helm" | "conda";

const lower = (s: string) => s.toLowerCase();
const baseName = (path: string) => path.split("/").filter(Boolean).pop() ?? "";

const FILE_PATTERNS: Record<InfoFormat, RegExp> = {
  pypi: /\.(whl|tar\.gz|zip|tar\.bz2|egg)$/i,
  debian: /\.(deb|udeb)$/i,
  cran: /\.(tar\.gz|tgz|zip)$/i,
  helm: /\.tgz$/i,
  conda: /\.(tar\.bz2|conda)$/i,
};

/** The info tab a file gets in a repository of `packageType`, if any. */
export function infoFormat(packageType: string, path: string): InfoFormat | undefined {
  const type = lower(packageType);
  const format = (type === "deb" ? "debian" : type) as InfoFormat;
  const pattern = FILE_PATTERNS[format];
  return pattern?.test(baseName(path)) ? format : undefined;
}

/** Properties that carry a format's metadata (set when the file is indexed). */
export const PROPERTY_PREFIX: Record<Exclude<InfoFormat, "pypi">, string> = {
  debian: "deb.",
  cran: "cran.",
  helm: "helm.",
  conda: "conda.",
};

const first = (props: ItemProperties, key: string) => props[key]?.find((v) => v.trim() !== "");

/**
 * Project name and version of a PyPI file: the `pypi.name` / `pypi.version`
 * properties, else the file name (`<name>-<ver>-<tags>.whl`, `<name>-<ver>.tar.gz`).
 */
export function pypiCoordinates(path: string, props: ItemProperties = {}): { name: string; version: string } | undefined {
  const name = first(props, "pypi.name");
  const version = first(props, "pypi.version");
  if (name && version) return { name, version };
  const file = baseName(path);
  if (/\.whl$/i.test(file)) {
    const [n, v] = file.split("-");
    return n && v ? { name: n, version: v } : undefined;
  }
  const stem = file.replace(/\.(tar\.gz|tar\.bz2|zip|egg)$/i, "");
  if (stem === file) return undefined;
  const at = stem.lastIndexOf("-");
  return at > 0 && at < stem.length - 1 ? { name: stem.slice(0, at), version: stem.slice(at + 1) } : undefined;
}

export type FormatField = { key: string; label: string; values: string[] };

/** The `<prefix>*` properties as fields, labelled without the prefix, sorted by label. */
export function formatFields(props: ItemProperties, prefix: string): FormatField[] {
  return Object.entries(props)
    .filter(([k]) => k.startsWith(prefix) && k.length > prefix.length)
    .map(([key, values]) => ({ key, label: key.slice(prefix.length), values }))
    .sort((a, b) => a.label.localeCompare(b.label));
}

/** A Debian indexing failure is recorded in a `deb.*` property whose name mentions a failure or error. */
const FAILURE_KEY = /(fail|error)/i;
export function splitDebianFields(fields: FormatField[]): { control: FormatField[]; failure?: string } {
  const failures = fields.filter((f) => FAILURE_KEY.test(f.label));
  const failure = failures.flatMap((f) => f.values).filter(Boolean).join("; ");
  return { control: fields.filter((f) => !FAILURE_KEY.test(f.label)), failure: failure || undefined };
}

// --- container images ---

export const MANIFEST = "manifest.json";
export const LIST_MANIFEST = "list.manifest.json";

/** A container tag: image name (may contain slashes) and tag, as stored `<image>/<tag>/`. */
export type DockerTag = { image: string; tag: string; folder: string };

const CONTAINER_TYPES = new Set(["docker", "oci", "helmoci"]);
export const isContainerRepo = (packageType: string) => CONTAINER_TYPES.has(lower(packageType));

/**
 * The tag a selection belongs to. A `manifest.json` / `list.manifest.json`
 * file names its tag folder; any other folder two or more levels deep may be
 * a tag (`confirmed: false`), which the tag list of its image settles.
 */
export function dockerTagOf(
  packageType: string,
  path: string,
  isFile: boolean,
): (DockerTag & { confirmed: boolean; manifest?: string }) | undefined {
  if (!isContainerRepo(packageType)) return undefined;
  const segs = path.split("/").filter(Boolean);
  if (isFile) {
    const file = segs[segs.length - 1];
    if ((file !== MANIFEST && file !== LIST_MANIFEST) || segs.length < 3) return undefined;
    const tagSegs = segs.slice(0, -1);
    return { image: tagSegs.slice(0, -1).join("/"), tag: tagSegs[tagSegs.length - 1], folder: tagSegs.join("/"), confirmed: true, manifest: file };
  }
  if (segs.length < 2) return undefined;
  const tag = segs[segs.length - 1];
  if (tag.startsWith("_") || tag.startsWith("sha256:")) return undefined;
  return { image: segs.slice(0, -1).join("/"), tag, folder: segs.join("/"), confirmed: false };
}

/** Stored file name of a blob: `sha256:<hex>` → `sha256__<hex>`. */
export const blobFile = (digest: string) => digest.replace(":", "__");
/** First 12 hex characters of a digest, as `docker history` shows ids. */
export const shortDigest = (digest: string) => digest.replace(/^[a-z0-9]+:/i, "").slice(0, 12);

export const platformLabel = (p: OciPlatform | undefined) =>
  p ? [p.os, p.architecture, p.variant].filter(Boolean).join("/") : "";

/** Bytes of the config and every layer of an image manifest. */
export const imageSize = (m: ImageManifest) =>
  (m.config?.size ?? 0) + (m.layers ?? []).reduce((sum, l) => sum + (l.size ?? 0), 0);

/** Image labels: from the config, else the `docker.label.<key>` properties. */
export function imageLabels(config: ImageConfig | undefined, props: ItemProperties = {}): { key: string; value: string }[] {
  const fromConfig = config?.config?.Labels;
  const entries = fromConfig
    ? Object.entries(fromConfig)
    : Object.entries(props)
        .filter(([k]) => k.startsWith("docker.label.") && k.length > "docker.label.".length)
        .map(([k, v]) => [k.slice("docker.label.".length), v.join(", ")] as const);
  return entries.map(([key, value]) => ({ key, value })).sort((a, b) => a.key.localeCompare(b.key));
}

export type LayerRow = { index: number; id: string; digest?: string; size?: number; created?: string; command?: string };

/**
 * One row per history entry, like `docker history` (oldest first): entries
 * that created a layer take the next layer of the manifest, empty ones have
 * no digest and no size. Without a config there is one row per layer.
 */
export function layerRows(manifest: ImageManifest, config?: ImageConfig): LayerRow[] {
  const layers = manifest.layers ?? [];
  const history = config?.history;
  if (!history?.length) {
    return layers.map((l, i) => ({ index: i + 1, id: shortDigest(l.digest), digest: l.digest, size: l.size }));
  }
  let next = 0;
  const rows: LayerRow[] = history.map((h, i) => {
    const layer = h.empty_layer ? undefined : layers[next++];
    return {
      index: i + 1,
      id: layer ? shortDigest(layer.digest) : "",
      digest: layer?.digest,
      size: layer ? layer.size : 0,
      created: h.created,
      command: h.created_by?.replace(/^\/bin\/sh -c #\(nop\)\s+/, "").trim(),
    };
  });
  // Layers the history does not account for (malformed config) are still listed.
  for (; next < layers.length; next++) {
    const l = layers[next];
    rows.push({ index: rows.length + 1, id: shortDigest(l.digest), digest: l.digest, size: l.size });
  }
  return rows;
}

/** Folder that holds a sub-manifest pushed by digest (REQ-OCI-038). */
export const digestManifestPath = (image: string, digest: string) => `${image}/${digest}/${MANIFEST}`;

export const isManifestList = (m: ImageManifest | ManifestList): m is ManifestList =>
  Array.isArray((m as ManifestList).manifests);
