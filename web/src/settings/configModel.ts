/**
 * System configuration sections of task 3.8: repository layouts, property
 * sets, the Maven indexer and the per-package-type switches.
 *
 * `GET /artifactory/api/system/configuration` answers the descriptor as XML;
 * the sections are read from it with DOMParser. Changes go out as a YAML
 * merge patch (`PATCH …/system/configuration`): maps merge by key, `null`
 * removes an entry and lists replace. JSON is valid YAML, so the patch is a
 * plain object.
 */
import type { MavenIndexer, PackageSettings, PredefinedValue, PropertyDefinition, PropertySet, RepoLayout } from "../api";
import type { MessageKey } from "../i18n/messages";

// --- reading the descriptor ---

const kids = (el: Element | null | undefined, name?: string): Element[] =>
  el ? Array.from(el.children).filter((c) => !name || c.localName === name) : [];
const kid = (el: Element | null | undefined, name: string): Element | undefined => kids(el, name)[0];
const text = (el: Element | null | undefined, name: string): string => kid(el, name)?.textContent?.trim() ?? "";
const bool = (el: Element | null | undefined, name: string, fallback = false): boolean => {
  const v = text(el, name).toLowerCase();
  return v === "" ? fallback : v === "true";
};

/** The `<config>` root, or `undefined` when the text is not a descriptor. */
export function parseDescriptor(xml: string | undefined): Element | undefined {
  if (!xml?.trim()) return undefined;
  const doc = new DOMParser().parseFromString(xml, "application/xml");
  if (doc.getElementsByTagName("parsererror").length > 0) return undefined;
  const root = doc.documentElement;
  return root?.localName === "config" ? root : undefined;
}

export function readLayouts(root: Element | undefined): RepoLayout[] {
  return kids(kid(root, "repoLayouts"), "repoLayout").map((l) => ({
    name: text(l, "name"),
    artifactPathPattern: text(l, "artifactPathPattern"),
    distinctiveDescriptorPathPattern: bool(l, "distinctiveDescriptorPathPattern"),
    descriptorPathPattern: text(l, "descriptorPathPattern"),
    folderIntegrationRevisionRegExp: text(l, "folderIntegrationRevisionRegExp"),
    fileIntegrationRevisionRegExp: text(l, "fileIntegrationRevisionRegExp"),
  }));
}

export function readPropertySets(root: Element | undefined): PropertySet[] {
  return kids(kid(root, "propertySets"), "propertySet").map((s) => ({
    name: text(s, "name"),
    visible: bool(s, "visible", true),
    properties: kids(kid(s, "properties"), "property").map((p) => ({
      name: text(p, "name"),
      closedPredefinedValues: bool(p, "closedPredefinedValues"),
      multipleChoice: bool(p, "multipleChoice"),
      predefinedValues: kids(kid(p, "predefinedValues"), "predefinedValue").map((v) => ({
        value: text(v, "value"),
        defaultValue: bool(v, "defaultValue"),
      })),
    })),
  }));
}

export const DEFAULT_INDEXER_CRON = "0 23 5 * * ?";

export function readIndexer(root: Element | undefined): MavenIndexer {
  const ix = kid(root, "indexer");
  return {
    enabled: bool(ix, "enabled"),
    cronExp: text(ix, "cronExp") || DEFAULT_INDEXER_CRON,
    includedRepositories: kids(kid(ix, "includedRepositories"), "repositoryRef")
      .map((r) => r.textContent?.trim() ?? "")
      .filter(Boolean),
  };
}

export function readPackageSettings(root: Element | undefined): PackageSettings {
  const out: PackageSettings = {};
  for (const type of kids(kid(root, "packageSettings"))) {
    out[type.localName] = Object.fromEntries(kids(type).map((s) => [s.localName, (s.textContent ?? "").trim().toLowerCase() === "true"]));
  }
  return out;
}

/** Everything this task reads, from the descriptor text; `undefined` when it cannot be read. */
export function readConfig(xml: string | undefined) {
  const root = parseDescriptor(xml);
  if (!root) return undefined;
  return {
    layouts: readLayouts(root),
    propertySets: readPropertySets(root),
    indexer: readIndexer(root),
    packages: readPackageSettings(root),
  };
}
export type ConfigSections = NonNullable<ReturnType<typeof readConfig>>;

// --- names ---

const NAME = /^[A-Za-z][A-Za-z0-9._-]*$/;
export type NameProblem = "required" | "invalid" | "duplicate";
/** Layout, property set and property names: a letter, then letters, digits, `.`, `_` or `-`; unique (case-insensitive). */
export function nameProblem(name: string, taken: string[]): NameProblem | undefined {
  const n = name.trim();
  if (!n) return "required";
  if (!NAME.test(n)) return "invalid";
  if (taken.some((o) => o.toLowerCase() === n.toLowerCase())) return "duplicate";
  return undefined;
}
export const NAME_PROBLEM_KEYS: Record<NameProblem, MessageKey> = {
  required: "settings.name.required",
  invalid: "settings.name.invalid",
  duplicate: "settings.name.duplicate",
};

// --- repository layouts ---

/** The layouts shipped with every site; they can be changed but not removed. */
export const BUILT_IN_LAYOUTS = [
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
export const isBuiltInLayout = (name: string) => BUILT_IN_LAYOUTS.includes(name);

export const NEW_LAYOUT: RepoLayout = {
  name: "",
  artifactPathPattern: "[orgPath]/[module]/[baseRev](-[folderItegRev])/[module]-[baseRev](-[fileItegRev])(-[classifier]).[ext]",
  distinctiveDescriptorPathPattern: false,
  descriptorPathPattern: "",
  folderIntegrationRevisionRegExp: "SNAPSHOT",
  fileIntegrationRevisionRegExp: "SNAPSHOT",
};

/** Name for a copy of `name` that no other layout uses: `<name>-copy`, `<name>-copy-2`, … */
export function copyName(name: string, taken: string[]): string {
  const lower = new Set(taken.map((t) => t.toLowerCase()));
  let candidate = `${name}-copy`;
  for (let i = 2; lower.has(candidate.toLowerCase()); i++) candidate = `${name}-copy-${i}`;
  return candidate;
}

/** Tokens a pattern can use; custom tokens are `[name<regex>]`. */
export const LAYOUT_TOKENS = ["org", "orgPath", "module", "baseRev", "folderItegRev", "fileItegRev", "classifier", "ext", "type"] as const;

const TOKEN = /\[(\w+)(?:<([^>]*)>)?\]/y;
const escapeRe = (s: string) => s.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");

export type PatternProblem = "required" | "missingTokens" | "unbalanced" | "invalid";

/**
 * The regular expression a layout pattern stands for. Tokens become named
 * groups (a token used again must repeat the first value), `( … )` is an
 * optional part, and the integration revision tokens use the layout's own
 * expressions. Throws on an unbalanced or invalid pattern.
 */
export function patternRegex(pattern: string, folderItegRe: string, fileItegRe: string): RegExp {
  const seen = new Set<string>();
  let out = "";
  let depth = 0;
  for (let i = 0; i < pattern.length; ) {
    const c = pattern[i];
    if (c === "[") {
      TOKEN.lastIndex = i;
      const m = TOKEN.exec(pattern);
      if (!m) throw new Error("invalid");
      const [, name, custom] = m;
      if (seen.has(name)) out += `\\k<${name}>`;
      else {
        seen.add(name);
        const body =
          custom !== undefined
            ? custom
            : name === "orgPath"
              ? ".+?"
              : name === "folderItegRev"
                ? folderItegRe || "[^/]+?"
                : name === "fileItegRev"
                  ? fileItegRe || "[^/]+?"
                  : "[^/]+?";
        out += `(?<${name}>(?:${body}))`;
      }
      i += m[0].length;
    } else if (c === "(") {
      depth++;
      out += "(?:";
      i++;
    } else if (c === ")") {
      if (--depth < 0) throw new Error("unbalanced");
      out += ")?";
      i++;
    } else {
      out += escapeRe(c);
      i++;
    }
  }
  if (depth !== 0) throw new Error("unbalanced");
  return new RegExp(`^${out}$`);
}

/** Why a layout's artifact (or descriptor) pattern cannot be saved, if it cannot. */
export function patternProblem(pattern: string, folderItegRe: string, fileItegRe: string): PatternProblem | undefined {
  const p = pattern.trim();
  if (!p) return "required";
  try {
    patternRegex(p, folderItegRe, fileItegRe);
  } catch (e) {
    return e instanceof Error && e.message === "unbalanced" ? "unbalanced" : "invalid";
  }
  if (!p.includes("[module]") || !p.includes("[baseRev]") || !(p.includes("[org]") || p.includes("[orgPath]"))) return "missingTokens";
  return undefined;
}
export const PATTERN_PROBLEM_KEYS: Record<PatternProblem, MessageKey> = {
  required: "layouts.pattern.required",
  missingTokens: "layouts.pattern.missingTokens",
  unbalanced: "layouts.pattern.unbalanced",
  invalid: "layouts.pattern.invalid",
};

/** `true` when `re` is not a valid regular expression (empty counts as valid: the token then matches any segment). */
export function regexProblem(re: string): boolean {
  try {
    new RegExp(re);
    return false;
  } catch {
    return true;
  }
}

export type LayoutProblems = {
  name?: NameProblem;
  artifact?: PatternProblem;
  descriptor?: PatternProblem;
  folderRe: boolean;
  fileRe: boolean;
};

export function layoutProblems(l: RepoLayout, others: string[]): LayoutProblems {
  const folderRe = regexProblem(l.folderIntegrationRevisionRegExp);
  const fileRe = regexProblem(l.fileIntegrationRevisionRegExp);
  const folder = folderRe ? "" : l.folderIntegrationRevisionRegExp;
  const file = fileRe ? "" : l.fileIntegrationRevisionRegExp;
  return {
    name: nameProblem(l.name, others),
    artifact: patternProblem(l.artifactPathPattern, folder, file),
    descriptor: l.distinctiveDescriptorPathPattern ? patternProblem(l.descriptorPathPattern, folder, file) : undefined,
    folderRe,
    fileRe,
  };
}
export const hasProblems = (p: LayoutProblems) => Boolean(p.name || p.artifact || p.descriptor || p.folderRe || p.fileRe);

export type LayoutTestResult =
  | { matched: "artifact" | "descriptor"; tokens: Record<string, string>; integration: boolean; org?: string }
  | { matched: false }
  | { error: true };

/** Match `path` against the layout's artifact pattern, then its descriptor pattern. */
export function testLayout(l: RepoLayout, rawPath: string): LayoutTestResult {
  const path = rawPath.trim().replace(/^\/+/, "");
  const tries: ["artifact" | "descriptor", string][] = [["artifact", l.artifactPathPattern]];
  if (l.distinctiveDescriptorPathPattern && l.descriptorPathPattern.trim()) tries.push(["descriptor", l.descriptorPathPattern]);
  for (const [kind, pattern] of tries) {
    let re: RegExp;
    try {
      re = patternRegex(pattern.trim(), l.folderIntegrationRevisionRegExp, l.fileIntegrationRevisionRegExp);
    } catch {
      return { error: true };
    }
    const m = re.exec(path);
    if (!m) continue;
    const tokens: Record<string, string> = {};
    for (const [k, v] of Object.entries(m.groups ?? {})) if (v !== undefined && v !== "") tokens[k] = v;
    const org = tokens.org ?? tokens.orgPath?.replace(/\//g, ".");
    return { matched: kind, tokens, integration: Boolean(tokens.folderItegRev || tokens.fileItegRev), org };
  }
  return { matched: false };
}

/** Order of the token rows in a test result: the known tokens first, custom ones after. */
export function orderedTokens(tokens: Record<string, string>): [string, string][] {
  const known = LAYOUT_TOKENS as readonly string[];
  return Object.entries(tokens).sort(([a], [b]) => {
    const ia = known.indexOf(a);
    const ib = known.indexOf(b);
    if (ia >= 0 && ib >= 0) return ia - ib;
    if (ia >= 0) return -1;
    if (ib >= 0) return 1;
    return a.localeCompare(b);
  });
}

const layoutBody = (l: RepoLayout) => ({
  artifactPathPattern: l.artifactPathPattern.trim(),
  distinctiveDescriptorPathPattern: l.distinctiveDescriptorPathPattern,
  descriptorPathPattern: l.distinctiveDescriptorPathPattern ? l.descriptorPathPattern.trim() : "",
  folderIntegrationRevisionRegExp: l.folderIntegrationRevisionRegExp.trim(),
  fileIntegrationRevisionRegExp: l.fileIntegrationRevisionRegExp.trim(),
});

/** Patch that saves `layout`, removing the old entry when it was renamed (`previous`). */
export function layoutPatch(layout: RepoLayout, previous?: string): Record<string, unknown> {
  const name = layout.name.trim();
  const layouts: Record<string, unknown> = {};
  if (previous && previous !== name) layouts[previous] = null;
  layouts[name] = layoutBody(layout);
  return { repoLayouts: layouts };
}
export const removeLayoutPatch = (name: string) => ({ repoLayouts: { [name]: null } });

// --- property sets ---

export type PropertyKind = "any" | "single" | "multi";
export const PROPERTY_KINDS: PropertyKind[] = ["any", "single", "multi"];
export const kindOf = (p: Pick<PropertyDefinition, "closedPredefinedValues" | "multipleChoice">): PropertyKind =>
  !p.closedPredefinedValues ? "any" : p.multipleChoice ? "multi" : "single";
export const withKind = (p: PropertyDefinition, kind: PropertyKind): PropertyDefinition => ({
  ...p,
  closedPredefinedValues: kind !== "any",
  multipleChoice: kind === "multi",
  // A single select keeps at most one default.
  predefinedValues:
    kind === "single"
      ? p.predefinedValues.map((v, i, all) => ({ ...v, defaultValue: v.defaultValue && all.findIndex((x) => x.defaultValue) === i }))
      : p.predefinedValues,
});

export type PropertyProblems = { name?: NameProblem; values?: "required" | "duplicate" | "blank"; defaults?: "tooMany" };

export function propertyProblems(p: PropertyDefinition, others: string[]): PropertyProblems {
  const out: PropertyProblems = { name: nameProblem(p.name, others) };
  const values = p.predefinedValues.map((v) => v.value.trim());
  if (values.some((v) => !v)) out.values = "blank";
  else if (new Set(values).size !== values.length) out.values = "duplicate";
  else if (p.closedPredefinedValues && values.length === 0) out.values = "required";
  if (kindOf(p) === "single" && p.predefinedValues.filter((v) => v.defaultValue).length > 1) out.defaults = "tooMany";
  return out;
}
export const propertyInvalid = (p: PropertyProblems) => Boolean(p.name || p.values || p.defaults);

const valuesMap = (values: PredefinedValue[]) => Object.fromEntries(values.map((v) => [v.value.trim(), { defaultValue: v.defaultValue }]));

/**
 * Patch that saves `set`. Properties and values that the stored set
 * (`stored`) had but `set` no longer has are removed with `null`, since the
 * patch merges; a renamed set removes its old entry.
 */
export function propertySetPatch(set: PropertySet, stored?: PropertySet): Record<string, unknown> {
  const name = set.name.trim();
  const sets: Record<string, unknown> = {};
  const renamed = stored !== undefined && stored.name !== name;
  if (renamed) sets[stored.name] = null;
  const properties: Record<string, unknown> = {};
  const before = renamed ? undefined : stored;
  for (const old of before?.properties ?? []) {
    if (!set.properties.some((p) => p.name.trim() === old.name)) properties[old.name] = null;
  }
  for (const p of set.properties) {
    const pname = p.name.trim();
    const was = before?.properties.find((o) => o.name === pname);
    const values: Record<string, unknown> = {};
    for (const v of was?.predefinedValues ?? []) {
      if (!p.predefinedValues.some((n) => n.value.trim() === v.value)) values[v.value] = null;
    }
    Object.assign(values, valuesMap(p.closedPredefinedValues ? p.predefinedValues : []));
    properties[pname] = { closedPredefinedValues: p.closedPredefinedValues, multipleChoice: p.multipleChoice, predefinedValues: values };
  }
  sets[name] = { visible: set.visible, properties };
  return { propertySets: sets };
}
export const removePropertySetPatch = (name: string) => ({ propertySets: { [name]: null } });

// --- Maven indexer and package switches ---

/** Package types the Maven indexer can index. */
export const INDEXABLE_TYPES = ["maven", "gradle", "ivy", "sbt"];

export const indexerPatch = (ix: MavenIndexer) => ({
  indexer: { enabled: ix.enabled, cronExp: ix.cronExp.trim(), includedRepositories: [...ix.includedRepositories] },
});

/** The global switches the Package settings page shows, per package type, with their default. */
export const PACKAGE_SWITCHES: { type: string; key: string; label: MessageKey; hint: MessageKey; fallback: boolean }[] = [
  { type: "rpm", key: "weakDependencies", label: "pkgset.rpm.weak", hint: "pkgset.rpm.weak.hint", fallback: false },
  { type: "rpm", key: "sha256Repomd", label: "pkgset.rpm.sha256", hint: "pkgset.rpm.sha256.hint", fallback: false },
  { type: "npm", key: "strictLayout", label: "pkgset.npm.strict", hint: "pkgset.npm.strict.hint", fallback: true },
  { type: "pypi", key: "normalizeNames", label: "pkgset.pypi.normalize", hint: "pkgset.pypi.normalize.hint", fallback: true },
];
export const PACKAGE_TYPES_WITH_SWITCHES = [...new Set(PACKAGE_SWITCHES.map((s) => s.type))];

export const switchValue = (settings: PackageSettings, type: string, key: string): boolean => {
  const fallback = PACKAGE_SWITCHES.find((s) => s.type === type && s.key === key)?.fallback ?? false;
  return settings[type]?.[key] ?? fallback;
};

/** Patch with only the switches that differ from what is stored. */
export function packageSettingsPatch(stored: PackageSettings, next: PackageSettings): Record<string, unknown> | undefined {
  const out: Record<string, Record<string, boolean>> = {};
  for (const s of PACKAGE_SWITCHES) {
    const v = switchValue(next, s.type, s.key);
    if (v !== switchValue(stored, s.type, s.key)) (out[s.type] ??= {})[s.key] = v;
  }
  return Object.keys(out).length > 0 ? { packageSettings: out } : undefined;
}

/** Hugging Face repositories can get their layout from before a migration back. */
export const isHuggingFace = (packageType: string) => packageType.toLowerCase().replace(/[^a-z]/g, "") === "huggingfaceml";
