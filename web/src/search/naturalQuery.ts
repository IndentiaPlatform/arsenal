/**
 * Natural-language artifact search: a deterministic parser (no network, no
 * model) that reads a Dutch or English question into structured criteria,
 * and the compilers from those criteria to the searches the page already
 * runs. An AQL `items.find(...)` is the one search API that combines every
 * criterion (format via the repositories' package types, repository, name,
 * path, size, dates, uploader, properties, downloads, sort and limit); when
 * the criteria fit one advanced-search form they open there as well.
 *
 * Every criterion keeps the spans of the question it was read from, so
 * removing a criterion removes those words and the question stays the one
 * source of truth.
 */
import type { MessageKey } from "../i18n/messages";
import type { AdvancedQuery, DateField } from "./advancedSearch";
import type { ArtifactRow } from "./artifactSearch";

export type NlSpan = [number, number];
export type TimeUnit = "hour" | "day" | "month" | "year";

/** A period as the question named it; `from`/`to` of the criterion are the computed bounds. */
export type DateRange =
  | { kind: "today" }
  | { kind: "yesterday" }
  | { kind: "last"; amount: number; unit: TimeUnit }
  | { kind: "this"; unit: "week" | "month" | "year" }
  | { kind: "since"; date: string }
  | { kind: "after"; date: string }
  | { kind: "before"; date: string }
  | { kind: "on"; date: string }
  | { kind: "between"; from: string; to: string }
  | { kind: "month"; year: number; month: number }
  | { kind: "year"; year: number };

export type SizeBound = { bytes: number; text: string; strict: boolean };
export type SortKey = "created" | "modified" | "size" | "name";
export type CountOp = "gt" | "gte" | "lt" | "lte";

export type NlCriterion =
  | { kind: "format"; group: string; ids: string[] }
  /** `known`: the exact key of a repository; otherwise repositories whose key contains it. */
  | { kind: "repo"; repo: string; known: boolean }
  /** Free words: each must occur in the name or the path. */
  | { kind: "text"; words: string[] }
  | { kind: "name"; pattern: string }
  | { kind: "path"; pattern: string }
  | { kind: "size"; min?: SizeBound; max?: SizeBound }
  /** `from` inclusive, `to` exclusive, both ISO instants (UTC), as AQL compares them. */
  | { kind: "date"; field: DateField; range: DateRange; from?: string; to?: string }
  | { kind: "user"; user: string }
  | { kind: "prop"; key: string; value: string }
  | { kind: "license"; license: string }
  | { kind: "tag"; tag: string }
  | { kind: "downloads"; op: CountOp | "none"; count: number }
  /** Not downloaded since `since` (ISO instant): never downloaded counts too. */
  | { kind: "unused"; range: DateRange; since: string }
  | { kind: "sort"; by: SortKey; desc: boolean }
  | { kind: "limit"; count: number };

export type NlItem = NlCriterion & { spans: NlSpan[] };
export type NlProblem = { kind: "size" | "date"; text: string };
export type NlParse = { text: string; criteria: NlItem[]; problems: NlProblem[] };

export type ParseOptions = {
  /** The clock: relative dates count back from it. */
  now?: Date;
  /** Known repository keys: a bare key or `in <key>` then names that repository. */
  repos?: string[];
};

export const DEFAULT_LIMIT = 500;
export const MAX_LIMIT = 5000;

// ---------------------------------------------------------------------------
// Vocabulary

/** Package formats by synonym; `ids` are repository package types (lowercase). */
export const FORMATS: { group: string; label: string; ids: string[]; words: string[] }[] = [
  { group: "pypi", label: "PyPI", ids: ["pypi"], words: ["pypi", "python", "pip"] },
  { group: "npm", label: "npm", ids: ["npm"], words: ["npm", "node.js", "nodejs", "node", "javascript", "js"] },
  {
    group: "docker",
    label: "Docker / OCI",
    ids: ["docker", "oci"],
    words: [
      "docker",
      "oci",
      "podman",
      "container-images",
      "container-image",
      "containers",
      "container",
      "images",
      "image",
    ],
  },
  { group: "maven", label: "Maven", ids: ["maven"], words: ["maven", "mvn", "java"] },
  { group: "gradle", label: "Gradle", ids: ["gradle"], words: ["gradle"] },
  {
    group: "helm",
    label: "Helm",
    ids: ["helm", "helmoci"],
    words: ["helm-charts", "helm-chart", "helm", "charts", "chart"],
  },
  { group: "go", label: "Go", ids: ["go"], words: ["golang", "go-modules", "go-module"] },
  { group: "cargo", label: "Cargo", ids: ["cargo"], words: ["cargo", "rust", "crates", "crate"] },
  { group: "nuget", label: "NuGet", ids: ["nuget"], words: ["nuget", "dotnet", ".net"] },
  { group: "gems", label: "RubyGems", ids: ["gems"], words: ["rubygems", "ruby", "gems", "gem"] },
  { group: "debian", label: "Debian", ids: ["debian"], words: ["debian", "ubuntu", "apt"] },
  { group: "rpm", label: "RPM", ids: ["rpm"], words: ["rpm", "rpms", "yum", "dnf"] },
  { group: "conda", label: "Conda", ids: ["conda"], words: ["conda", "anaconda"] },
  { group: "cran", label: "CRAN", ids: ["cran"], words: ["cran"] },
  { group: "terraform", label: "Terraform", ids: ["terraform"], words: ["terraform"] },
  { group: "conan", label: "Conan", ids: ["conan"], words: ["conan"] },
  { group: "composer", label: "Composer", ids: ["composer"], words: ["composer", "php"] },
  { group: "ansible", label: "Ansible", ids: ["ansible"], words: ["ansible"] },
  { group: "chef", label: "Chef", ids: ["chef"], words: ["chef"] },
  { group: "cocoapods", label: "CocoaPods", ids: ["cocoapods"], words: ["cocoapods"] },
  { group: "swift", label: "Swift", ids: ["swift"], words: ["swift"] },
  { group: "pub", label: "Pub", ids: ["pub"], words: ["dart", "flutter"] },
  { group: "alpine", label: "Alpine", ids: ["alpine"], words: ["alpine", "apk"] },
  { group: "vagrant", label: "Vagrant", ids: ["vagrant"], words: ["vagrant"] },
  {
    group: "models",
    label: "Hugging Face / ML",
    ids: ["huggingfaceml", "machinelearning"],
    words: ["huggingface", "hugging face", "modellen", "models", "model", "ml"],
  },
  { group: "generic", label: "Generic", ids: ["generic"], words: ["generic", "generieke", "generiek"] },
];
const FORMAT_BY_WORD = new Map(FORMATS.flatMap((f) => f.words.map((w) => [w, f] as const)));
export const formatLabel = (group: string) => FORMATS.find((f) => f.group === group)?.label ?? group;

/** Words that only fill the sentence. */
const STOPWORDS = new Set(
  (
    "a an the of and or with for to in on at from by is are be all any some show find search list give get me my please which what that who " +
    "where there those these it its than then also only just files file artifacts artifact packages package items item versions version results " +
    "de het een van met en of voor naar in op uit bij door is zijn alle alles elke welke wat die dat deze dit er toon zoek zoeken vind geef " +
    "laat zien mij me graag aub svp bestanden bestand artefacten artefact pakketten pakket paketten versies versie resultaten dan als ook nog " +
    "libraries library bibliotheken modules module stuff things dingen spullen everything anything something iets niks hebben have has heb were was werden waren wordt worden did do does doe can kan could kun kunt hoeveel how many first eerst bovenaan"
  ).split(" "),
);

const MONTHS: Record<string, number> = {
  januari: 1, january: 1, jan: 1,
  februari: 2, february: 2, feb: 2,
  maart: 3, march: 3, mrt: 3, mar: 3,
  april: 4, apr: 4,
  mei: 5, may: 5,
  juni: 6, june: 6, jun: 6,
  juli: 7, july: 7, jul: 7,
  augustus: 8, august: 8, aug: 8,
  september: 9, sept: 9, sep: 9,
  oktober: 10, october: 10, okt: 10, oct: 10,
  november: 11, nov: 11,
  december: 12, dec: 12,
}; // prettier-ignore

const NUMBER_WORDS: Record<string, number> = {
  een: 1, "één": 1, a: 1, an: 1, one: 1, twee: 2, two: 2, drie: 3, three: 3, vier: 4, four: 4, vijf: 5, five: 5,
  zes: 6, six: 6, zeven: 7, seven: 7, acht: 8, eight: 8, negen: 9, nine: 9, tien: 10, ten: 10, twaalf: 12, twelve: 12,
}; // prettier-ignore

const UNIT_BYTES: Record<string, number> = { b: 1, k: 1024, m: 1024 ** 2, g: 1024 ** 3, t: 1024 ** 4 };
const UNIT_LABEL: Record<string, string> = { b: "B", k: "KB", m: "MB", g: "GB", t: "TB" };

// ---------------------------------------------------------------------------
// Regular-expression fragments (matched against the lowercased question)

const alt = (words: string[]) =>
  [...words]
    .sort((a, b) => b.length - a.length)
    .map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/ /g, "\\s+"))
    .join("|");

const END = "(?![\\p{L}\\p{N}_])";
const NUM = "(\\d+(?:[.,]\\d+)?)";
const UNIT = "(bytes?|b|kib|kb|kilobytes?|k|mib|mb|megabytes?|m|gib|gb|gigabytes?|g|tib|tb|terabytes?|t)";
const NUMW = `(\\d+|${alt(Object.keys(NUMBER_WORDS))})`;
const UNITW =
  "(uren|uur|hours?|dagen|dag|days?|weken|week|weeks|maanden|maand|months?|kwartalen|kwartaal|quarters?|jaren|jaar|years?)";
const MONTH = `(?:${alt(Object.keys(MONTHS))})\\.?`;
const DATE =
  `(?:\\d{4}-\\d{1,2}-\\d{1,2}|\\d{1,2}[-/.]\\d{1,2}[-/.]\\d{4}` +
  `|\\d{1,2}(?:ste|de|e|st|nd|rd|th)?\\s+${MONTH}(?:,?\\s+\\d{4})?|${MONTH}\\s+\\d{1,2}(?!\\d)(?:st|nd|rd|th)?(?:,?\\s+\\d{4})?)`;
const NAME = "([\\p{L}\\p{N}_][\\p{L}\\p{N}_.@-]*)";
const VALUE = "(\"[^\"]*\"|'[^']*'|[^\\s,;]+)";
const PRE_DATE = "(?:(?:van|from|of|in|uit|during|tijdens)\\s+)?(?:de\\s+|het\\s+|the\\s+)?";
const SORT_WORDS =
  "nieuwste|newest|meest\\s+recente?|most\\s+recent|recentste|latest|oudste|oldest|grootste|largest|biggest|zwaarste|kleinste|smallest";
const FIELD_CREATED =
  "ge[üu]ploade?|uploaded|uploads?|gepubliceerde?|published|gedeployde?|deployed|aangemaakte?|created|toegevoegde?|added|gepushte?|pushed";
const FIELD_MODIFIED = "gewijzigde?|aangepaste?|bijgewerkte?|modified|updated|changed|veranderde?";
const FIELD_DOWNLOADED = "gedownloade?|downloaded";
const FILE_NOUN = "(?:[-\\s](?:files?|bestand(?:en)?))";
const EXT_WORDS: Record<string, string> = {
  jar: "jar", jars: "jar", war: "war", wars: "war", ear: "ear", ears: "ear", pom: "pom", poms: "pom", wheel: "whl", wheels: "whl",
  whl: "whl", zip: "zip", zips: "zip", tgz: "tgz", tarball: "tgz", tarballs: "tgz", nupkg: "nupkg", gguf: "gguf",
  safetensors: "safetensors", onnx: "onnx", deb: "deb", debs: "deb",
}; // prettier-ignore

/** Words a captured name or value may not be (they belong to the sentence). */
const KEYWORDS = new Set([
  ...STOPWORDS,
  "naam", "name", "size", "grootte", "datum", "date", "downloads", "today", "vandaag", "yesterday", "gisteren", "last", "vorige",
  "afgelopen", "this", "deze", "dit", "since", "sinds", "before", "after", "tag", "tagged", "license", "licentie", "repo", "repository",
]); // prettier-ignore
/** Keywords and month names: a repository, license or tag is never one of them. */
const RESERVED = new Set([...KEYWORDS, ...Object.keys(MONTHS)]);

// ---------------------------------------------------------------------------
// Dates (local calendar days; ISO instants for AQL)

const pad = (n: number) => String(n).padStart(2, "0");
export const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const dayOf = (s: string) => {
  const [y, m, d] = s.split("-").map(Number);
  return new Date(y, m - 1, d);
};
const addDays = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
const startOfDay = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate());

/** `now` moved back by `amount` units; months clamp to the last day (31 March - 1 month = 28/29 February). */
export function shiftBack(now: Date, amount: number, unit: TimeUnit): Date {
  if (unit === "hour") return new Date(now.getTime() - amount * 3_600_000);
  if (unit === "day") {
    const d = new Date(now);
    d.setDate(d.getDate() - amount);
    return d;
  }
  const months = unit === "year" ? amount * 12 : amount;
  const total = now.getFullYear() * 12 + now.getMonth() - months;
  const y = Math.floor(total / 12);
  const m = total - y * 12;
  const last = new Date(y, m + 1, 0).getDate();
  const d = new Date(now);
  d.setFullYear(y, m, Math.min(now.getDate(), last));
  return d;
}

/** Valid calendar date as `YYYY-MM-DD`, or `undefined`. */
function validDay(y: number, m: number, d: number): string | undefined {
  const date = new Date(y, m - 1, d);
  return date.getFullYear() === y && date.getMonth() === m - 1 && date.getDate() === d
    ? `${y}-${pad(m)}-${pad(d)}`
    : undefined;
}

/** Reads one `DATE` match; a date without a year is its most recent day up to today. */
export function readDate(text: string, now: Date): string | undefined {
  const s = text.trim().replace(/\s+/g, " ").replace(/,/g, "");
  let m = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(s);
  if (m) return validDay(+m[1], +m[2], +m[3]);
  m = /^(\d{1,2})[-/.](\d{1,2})[-/.](\d{4})$/.exec(s);
  if (m) return validDay(+m[3], +m[2], +m[1]);
  let day: number;
  let month: number;
  let year: number | undefined;
  m = /^(\d{1,2})(?:ste|de|e|st|nd|rd|th)? ([a-z]+)\.?(?: (\d{4}))?$/.exec(s);
  const n = /^([a-z]+)\.? (\d{1,2})(?:st|nd|rd|th)?(?: (\d{4}))?$/.exec(s);
  if (m && MONTHS[m[2]]) [day, month, year] = [+m[1], MONTHS[m[2]], m[3] ? +m[3] : undefined];
  else if (n && MONTHS[n[1]]) [day, month, year] = [+n[2], MONTHS[n[1]], n[3] ? +n[3] : undefined];
  else return undefined;
  if (year !== undefined) return validDay(year, month, day);
  const thisYear = validDay(now.getFullYear(), month, day);
  if (thisYear && thisYear <= ymd(now)) return thisYear;
  return validDay(now.getFullYear() - 1, month, day);
}

/** The bounds of a period: `from` inclusive, `to` exclusive. */
export function rangeBounds(range: DateRange, now: Date): { from?: Date; to?: Date } {
  const today = startOfDay(now);
  switch (range.kind) {
    case "today":
      return { from: today };
    case "yesterday":
      return { from: addDays(today, -1), to: today };
    case "last":
      return { from: shiftBack(now, range.amount, range.unit) };
    case "this":
      if (range.unit === "week") return { from: addDays(today, -((today.getDay() + 6) % 7)) };
      return {
        from:
          range.unit === "month" ? new Date(now.getFullYear(), now.getMonth(), 1) : new Date(now.getFullYear(), 0, 1),
      };
    case "since":
      return { from: dayOf(range.date) };
    case "after":
      return { from: addDays(dayOf(range.date), 1) };
    case "before":
      return { to: dayOf(range.date) };
    case "on":
      return { from: dayOf(range.date), to: addDays(dayOf(range.date), 1) };
    case "between": {
      const [a, b] = range.from <= range.to ? [range.from, range.to] : [range.to, range.from];
      return { from: dayOf(a), to: addDays(dayOf(b), 1) };
    }
    case "month":
      return { from: new Date(range.year, range.month - 1, 1), to: new Date(range.year, range.month, 1) };
    case "year":
      return { from: new Date(range.year, 0, 1), to: new Date(range.year + 1, 0, 1) };
  }
}

const UNIT_OF: [RegExp, TimeUnit, number][] = [
  [/^(uren|uur|hours?)$/, "hour", 1],
  [/^(dagen|dag|days?)$/, "day", 1],
  [/^(weken|week|weeks)$/, "day", 7],
  [/^(maanden|maand|months?)$/, "month", 1],
  [/^(kwartalen|kwartaal|quarters?)$/, "month", 3],
  [/^(jaren|jaar|years?)$/, "year", 1],
];
function period(amount: number, unitWord: string): { amount: number; unit: TimeUnit } | undefined {
  const hit = UNIT_OF.find(([re]) => re.test(unitWord));
  return hit ? { amount: amount * hit[2], unit: hit[1] } : undefined;
}
const numberOf = (s: string) => (/^\d+$/.test(s) ? Number(s) : NUMBER_WORDS[s]);

// ---------------------------------------------------------------------------
// Rules

type Ctx = { text: string; now: Date; repos: Map<string, string>; fields: { at: number; field: DateField }[] };
type Hit = { criteria?: NlCriterion[]; problem?: NlProblem; field?: DateField };
type Rule = { re: RegExp; make: (m: RegExpExecArray, ctx: Ctx, at: number) => Hit | null };

const rule = (source: string, make: Rule["make"]): Rule => ({ re: new RegExp(`${source}${END}`, "uyd"), make });

/** Original-case text of group `g` (the rules match the lowercased question). */
const orig = (m: RegExpExecArray, ctx: Ctx, g: number) => {
  const at = m.indices?.[g];
  return at ? ctx.text.slice(at[0], at[1]) : (m[g] ?? "");
};
const unquote = (s: string) => s.replace(/^(["'])(.*)\1$/, "$2");

function dateHit(range: DateRange, ctx: Ctx): Hit {
  const { from, to } = rangeBounds(range, ctx.now);
  return { criteria: [{ kind: "date", field: "created", range, from: from?.toISOString(), to: to?.toISOString() }] };
}
function dated(text: string, ctx: Ctx, make: (date: string) => DateRange): Hit {
  const date = readDate(text, ctx.now);
  return date ? dateHit(make(date), ctx) : { problem: { kind: "date", text: text.trim() } };
}
function sizeBound(num: string, unit: string, strict: boolean): SizeBound {
  const u = unit[0] === "b" ? "b" : unit[0];
  const n = Number(num.replace(",", "."));
  return { bytes: Math.round(n * UNIT_BYTES[u]), text: `${String(n)} ${UNIT_LABEL[u]}`, strict };
}
const strictFor = (word: string) =>
  !/^(?:minstens|minimaal|tenminste|at\s+least|hoogstens|maximaal|max(?:imum)?|at\s+most|>=|<=)$/.test(word.trim());
const isReserved = (v: string) => RESERVED.has(v.toLowerCase());
/** A person may be called Jan or May: only the sentence keywords are refused. */
const isKeyword = (v: string) => KEYWORDS.has(v.toLowerCase());

const SIZE_MIN =
  "groter(?:\\s+dan)?|larger(?:\\s+than)?|bigger(?:\\s+than)?|greater(?:\\s+than)?|zwaarder\\s+dan|heavier\\s+than|meer\\s+dan|more\\s+than|over|boven|above|ruim|minstens|minimaal|tenminste|at\\s+least|>=|>";
const SIZE_MAX =
  "kleiner(?:\\s+dan)?|smaller(?:\\s+than)?|lichter\\s+dan|lighter\\s+than|minder\\s+dan|less\\s+than|onder|under|below|beneden|hoogstens|maximaal|max(?:imum)?|at\\s+most|<=|<";
const SIZE_PRE = "(?:(?:size|grootte|bestandsgrootte|filesize)\\s*(?:is\\s+)?)?";

/** The order a single word asks for ("newest", "grootste", ...). */
function sortWord(word: string): NlCriterion {
  if (/^(oudste|oldest)$/.test(word)) return { kind: "sort", by: "created", desc: false };
  if (/^(grootste|largest|biggest)$/.test(word)) return { kind: "sort", by: "size", desc: true };
  if (/^(kleinste|smallest)$/.test(word)) return { kind: "sort", by: "size", desc: false };
  return { kind: "sort", by: "created", desc: true };
}

const RULES: Rule[] = [
  // Downloads: unused since, never, counts.
  rule(
    `(?:niet|not|nooit|never)\\s+(?:meer\\s+)?(?:gedownload|downloaded|gebruikt|used)\\s+(?:sinds|since|sedert)\\s+(${DATE})`,
    (m, ctx) => {
      const date = readDate(m[1], ctx.now);
      if (!date) return { problem: { kind: "date", text: m[1] } };
      const range: DateRange = { kind: "since", date };
      return { criteria: [{ kind: "unused", range, since: dayOf(date).toISOString() }] };
    },
  ),
  rule(
    `(?:niet|not)\\s+(?:meer\\s+)?(?:gedownload|downloaded|gebruikt|used)\\s+(?:in\\s+)?(?:de\\s+|the\\s+)?(?:afgelopen|laatste|voorbije|past|last)\\s+${NUMW}\\s+${UNITW}`,
    (m, ctx) => {
      const p = period(numberOf(m[1]), m[2]);
      if (!p) return null;
      const range: DateRange = { kind: "last", ...p };
      return { criteria: [{ kind: "unused", range, since: shiftBack(ctx.now, p.amount, p.unit).toISOString() }] };
    },
  ),
  rule(
    "(?:zonder|without|geen|no|zero|nul)\\s+downloads?|(?:nooit|never|niet|not)\\s+(?:gedownload|downloaded)|0\\s+downloads?",
    () => ({
      criteria: [{ kind: "downloads", op: "none", count: 0 }],
    }),
  ),
  rule(
    "(meer\\s+dan|more\\s+than|over|ruim|boven|above|minstens|minimaal|tenminste|at\\s+least|>=|>)\\s*(\\d+)\\+?\\s+(?:downloads?|keer\\s+gedownload|times\\s+downloaded)",
    (m) => ({ criteria: [{ kind: "downloads", op: strictFor(m[1]) ? "gt" : "gte", count: Number(m[2]) }] }),
  ),
  rule(
    "(minder\\s+dan|less\\s+than|fewer\\s+than|onder|under|hoogstens|at\\s+most|<=|<)\\s*(\\d+)\\s+(?:downloads?|keer\\s+gedownload|times\\s+downloaded)",
    (m) => ({
      criteria: [{ kind: "downloads", op: strictFor(m[1]) ? "lt" : "lte", count: Number(m[2]) }],
    }),
  ),
  rule("downloads?\\s*(>=|<=|>|<|=)\\s*(\\d+)", (m) => {
    const n = Number(m[2]);
    const op: Record<string, CountOp | "none"> = { ">": "gt", ">=": "gte", "<": "lt", "<=": "lte" };
    if (m[1] === "=")
      return {
        criteria: [n === 0 ? { kind: "downloads", op: "none", count: 0 } : { kind: "downloads", op: "gte", count: n }],
      };
    return { criteria: [{ kind: "downloads", op: op[m[1]], count: n }] };
  }),
  rule("(\\d+)(\\+)?\\s+downloads?", (m) => ({
    criteria: [
      Number(m[1]) === 0
        ? { kind: "downloads", op: "none", count: 0 }
        : { kind: "downloads", op: "gte", count: Number(m[1]) },
    ],
  })),

  // Size.
  rule(`${SIZE_PRE}(?:tussen|between)\\s+${NUM}\\s*${UNIT}?\\s*(?:en|and|tot|to|-)\\s*${NUM}\\s*${UNIT}`, (m) => {
    const a = sizeBound(m[1], m[2] ?? m[4], false);
    const b = sizeBound(m[3], m[4], false);
    const [min, max] = a.bytes <= b.bytes ? [a, b] : [b, a];
    return { criteria: [{ kind: "size", min, max }] };
  }),
  rule(`${SIZE_PRE}(${SIZE_MIN})\\s*${NUM}\\s*${UNIT}`, (m) => ({
    criteria: [{ kind: "size", min: sizeBound(m[2], m[3], strictFor(m[1])) }],
  })),
  rule(`${SIZE_PRE}(${SIZE_MAX})\\s*${NUM}\\s*${UNIT}`, (m) => ({
    criteria: [{ kind: "size", max: sizeBound(m[2], m[3], strictFor(m[1])) }],
  })),
  rule("(?:groter|larger|bigger|greater|kleiner|smaller)\\s+(?:dan|than)\\s+([^\\s,;]+)", (m, ctx, at) => ({
    problem: { kind: "size", text: ctx.text.slice(at, at + m[0].length) },
  })),

  // Uploader (before dates: "door jan" is a person, not January).
  rule(`(?:(${FIELD_CREATED})\\s+)?(?:door|by)\\s+(?:(?:de\\s+|the\\s+)?(?:gebruiker|user)\\s+)?${NAME}`, (m, ctx) => {
    const user = orig(m, ctx, 2);
    if (isKeyword(user) || /^\d/.test(user)) return null;
    return { criteria: [{ kind: "user", user }], field: "created" };
  }),
  rule(`(?:van|from|of)\\s+(?:de\\s+|the\\s+)?(?:gebruiker|user)\\s+${NAME}`, (m, ctx) => ({
    criteria: [{ kind: "user", user: orig(m, ctx, 1) }],
  })),
  rule(`(?:uploader|creator|auteur|author|maker|created_by)\\s*[:=]?\\s*${NAME}`, (m, ctx) => ({
    criteria: [{ kind: "user", user: orig(m, ctx, 1) }],
  })),

  // Dates.
  rule(`(?:(?:van|from)\\s+)?(?:tussen|between)\\s+(${DATE})\\s+(?:en|and|tot|to|-)\\s+(${DATE})`, (m, ctx) => {
    const [a, b] = [readDate(m[1], ctx.now), readDate(m[2], ctx.now)];
    if (!a || !b) return { problem: { kind: "date", text: !a ? m[1] : m[2] } };
    return dateHit({ kind: "between", from: a <= b ? a : b, to: a <= b ? b : a }, ctx);
  }),
  rule(`(?:van|from)\\s+(${DATE})\\s+(?:tot\\s+en\\s+met|t/m|tot|to|until|till|-)\\s+(${DATE})`, (m, ctx) => {
    const [a, b] = [readDate(m[1], ctx.now), readDate(m[2], ctx.now)];
    if (!a || !b) return { problem: { kind: "date", text: !a ? m[1] : m[2] } };
    return dateHit({ kind: "between", from: a <= b ? a : b, to: a <= b ? b : a }, ctx);
  }),
  rule(`(?:sinds|since|vanaf|starting|from)\\s+(${DATE})`, (m, ctx) =>
    dated(m[1], ctx, (date) => ({ kind: "since", date })),
  ),
  rule(`(?:sinds|since|vanaf|starting)\\s+(${MONTH})(?:\\s+(\\d{4}))?`, (m, ctx) => {
    const month = MONTHS[m[1].replace(".", "")];
    let year = m[2] ? Number(m[2]) : ctx.now.getFullYear();
    if (!m[2] && month > ctx.now.getMonth() + 1) year -= 1;
    return dateHit({ kind: "since", date: `${year}-${pad(month)}-01` }, ctx);
  }),
  rule("(?:sinds|since|vanaf|starting)\\s+((?:19|20)\\d{2})", (m, ctx) =>
    dateHit({ kind: "since", date: `${m[1]}-01-01` }, ctx),
  ),
  rule(`(?:na|after)\\s+(${DATE})`, (m, ctx) => dated(m[1], ctx, (date) => ({ kind: "after", date }))),
  rule(`(?:v[oó][oó]r|before|tot|until|till|eerder\\s+dan|earlier\\s+than)\\s+(${DATE})`, (m, ctx) =>
    dated(m[1], ctx, (date) => ({ kind: "before", date })),
  ),
  rule(`(?:ouder\\s+dan|older\\s+than)\\s+${NUMW}\\s+${UNITW}`, (m, ctx) => {
    const p = period(numberOf(m[1]), m[2]);
    return p ? dateHit({ kind: "before", date: ymd(shiftBack(ctx.now, p.amount, p.unit)) }, ctx) : null;
  }),
  rule(`(?:(?:op|on)\\s+)?(${DATE})`, (m, ctx) => dated(m[1], ctx, (date) => ({ kind: "on", date }))),
  rule("(?:(?:van|from|of|sinds|since)\\s+)?(?:vandaag|today)", (_m, ctx) => dateHit({ kind: "today" }, ctx)),
  rule("(sinds|since)\\s+(?:gisteren|yesterday)", (_m, ctx) =>
    dateHit({ kind: "since", date: ymd(addDays(ctx.now, -1)) }, ctx),
  ),
  rule("(?:(?:van|from|of)\\s+)?(?:gisteren|yesterday)", (_m, ctx) => dateHit({ kind: "yesterday" }, ctx)),
  rule("(?:van\\s+)?eergisteren", (_m, ctx) => dateHit({ kind: "on", date: ymd(addDays(ctx.now, -2)) }, ctx)),
  rule(
    `(?:(?:in|van|from|of|uit|during|tijdens|sinds|since|within|binnen)\\s+)?(?:de\\s+|het\\s+|the\\s+)?(?:afgelopen|laatste|voorbije|past|last|previous)\\s+${NUMW}\\s+${UNITW}`,
    (m, ctx) => {
      const p = period(numberOf(m[1]), m[2]);
      return p ? dateHit({ kind: "last", ...p }, ctx) : null;
    },
  ),
  rule(
    `(?:(?:in|van|from|of|uit|during|tijdens|sinds|since)\\s+)?(?:de\\s+|het\\s+|the\\s+)?(?:vorige|vorig|afgelopen|voorbije|laatste|past|last|previous)\\s+(dag|day|week|maand|month|kwartaal|quarter|jaar|year)`,
    (m, ctx) => {
      const p = period(1, m[1]);
      return p ? dateHit({ kind: "last", ...p }, ctx) : null;
    },
  ),
  rule(`${PRE_DATE}(?:deze|dit|this|current|huidige)\\s+(week|maand|month|jaar|year)`, (m, ctx) =>
    dateHit(
      { kind: "this", unit: m[1] === "week" ? "week" : m[1] === "maand" || m[1] === "month" ? "month" : "year" },
      ctx,
    ),
  ),
  rule(`(?:(?:in|van|uit|during|tijdens|of|from)\\s+)(${MONTH})(?:\\s+(\\d{4}))?|(${MONTH})\\s+(\\d{4})`, (m, ctx) => {
    const name = (m[1] ?? m[3]).replace(".", "");
    const month = MONTHS[name];
    const given = m[2] ?? m[4];
    let year = given ? Number(given) : ctx.now.getFullYear();
    if (!given && month > ctx.now.getMonth() + 1) year -= 1;
    return dateHit({ kind: "month", year, month }, ctx);
  }),
  rule("(?:in|van|uit|during|tijdens|of|from)\\s+((?:19|20)\\d{2})", (m, ctx) =>
    dateHit({ kind: "year", year: Number(m[1]) }, ctx),
  ),

  // Sort and limit.
  rule(`(?:top|eerste|first)\\s+(\\d+)`, (m) => ({ criteria: [{ kind: "limit", count: Number(m[1]) }] })),
  rule(
    `(laatste|last|latest|nieuwste|newest|recentste|most\\s+recent|oudste|oldest|grootste|largest|biggest|kleinste|smallest)\\s+(\\d+)(?![\\d.,])`,
    (m) => ({
      criteria: [sortWord(m[1]), { kind: "limit", count: Number(m[2]) }],
    }),
  ),
  rule(`(\\d+)(?=\\s+(?:${SORT_WORDS}))`, (m) => ({ criteria: [{ kind: "limit", count: Number(m[1]) }] })),
  rule(
    "(?:limit|maximaal|maximum|max|hoogstens|at\\s+most)\\s+(\\d+)(?:\\s+(?:resultaten|results|items|hits|stuks))?",
    (m) => ({
      criteria: [{ kind: "limit", count: Number(m[1]) }],
    }),
  ),
  rule("(\\d+)\\s+(?:resultaten|results|hits|stuks)", (m) => ({ criteria: [{ kind: "limit", count: Number(m[1]) }] })),
  rule(
    "(?:gesorteerd|sorteer|sorted|sort|order(?:ed)?|orden)\\s+(?:op|by|naar|on)\\s+(naam|name|grootte|size|datum|date|uploaddatum|upload\\s+date|aanmaakdatum|created|wijzigingsdatum|gewijzigd|modified|leeftijd|age)(?:\\s+(oplopend|aflopend|ascending|descending|asc|desc))?",
    (m) => {
      const by: SortKey = /naam|name/.test(m[1])
        ? "name"
        : /grootte|size/.test(m[1])
          ? "size"
          : /wijzig|modified/.test(m[1])
            ? "modified"
            : "created";
      const dir = m[2] ? /aflopend|desc/.test(m[2]) : by === "created" || by === "modified" || by === "size";
      return { criteria: [{ kind: "sort", by, desc: by === "name" ? /aflopend|desc/.test(m[2] ?? "") : dir }] };
    },
  ),
  rule("laatst\\s+(?:gewijzigde?|aangepaste?|bijgewerkte?)|recently\\s+(?:modified|updated|changed)", () => ({
    criteria: [{ kind: "sort", by: "modified", desc: true }],
  })),
  rule(
    `nieuwste|newest|meest\\s+recente?|most\\s+recent|recentste|latest|laatst\\s+(?:${FIELD_CREATED})|recently\\s+(?:uploaded|added|published)|recente?|recently`,
    () => ({
      criteria: [{ kind: "sort", by: "created", desc: true }],
    }),
  ),
  rule("oudste|oldest", () => ({ criteria: [{ kind: "sort", by: "created", desc: false }] })),
  rule("grootste|largest|biggest|zwaarste|heaviest", () => ({ criteria: [{ kind: "sort", by: "size", desc: true }] })),
  rule("kleinste|smallest|lichtste|lightest", () => ({ criteria: [{ kind: "sort", by: "size", desc: false }] })),
  rule("alfabetisch|alphabetical(?:ly)?|a-z|op\\s+naam|by\\s+name", () => ({
    criteria: [{ kind: "sort", by: "name", desc: false }],
  })),
  rule("z-a", () => ({ criteria: [{ kind: "sort", by: "name", desc: true }] })),

  // License and tags (before properties: `license=mit` is a license).
  rule(
    `(?:(?:met|with|onder|under)\\s+(?:de\\s+|het\\s+|the\\s+|een\\s+|a\\s+)?)?(?:licentie|license|licence|licensed\\s+under|gelicentieerd\\s+onder)\\s*[:=]?\\s*([\\p{L}\\p{N}][\\p{L}\\p{N}_.+-]*)`,
    (m, ctx) => (isReserved(m[1]) ? null : { criteria: [{ kind: "license", license: orig(m, ctx, 1) }] }),
  ),
  rule("([\\p{L}\\p{N}][\\p{L}\\p{N}_.+]*)[-\\s](?:licentie|license|licence|licensed|gelicentieerd)", (m, ctx) =>
    isReserved(m[1]) ? null : { criteria: [{ kind: "license", license: orig(m, ctx, 1) }] },
  ),
  rule(
    "(?:(?:met|with)\\s+(?:de\\s+|the\\s+)?)?(?:tagged|getagd|getagged|tags?)\\s*(?:als\\s+|as\\s+)?[:=]?\\s*([\\p{L}\\p{N}_][\\p{L}\\p{N}_.-]*)",
    (m, ctx) => (isReserved(m[1]) ? null : { criteria: [{ kind: "tag", tag: orig(m, ctx, 1) }] }),
  ),

  // Properties.
  rule(
    `(?:(?:met\\s+|with\\s+)?(?:property|prop|eigenschap|label|attribuut|attribute)\\s+)?@?([a-z_][\\w.-]*)\\s*(?:==|=)\\s*${VALUE}`,
    (m, ctx) => ({
      criteria: [{ kind: "prop", key: orig(m, ctx, 1), value: unquote(orig(m, ctx, 2)) }],
    }),
  ),
  rule(
    `(?:property|prop|eigenschap|attribuut|attribute)\\s+([a-z_][\\w.-]*)\\s+(?:is|met\\s+waarde|with\\s+value|:)\\s+${VALUE}`,
    (m, ctx) => ({
      criteria: [{ kind: "prop", key: orig(m, ctx, 1), value: unquote(orig(m, ctx, 2)) }],
    }),
  ),

  // Repository.
  rule(
    `(?:(?:in|uit|from|op|on)\\s+)?(?:de\\s+|het\\s+|the\\s+)?(?:repository|repositories|repos|repo|opslagplaats)\\s*[:=]?\\s*([\\p{L}\\p{N}_][\\p{L}\\p{N}_.-]*)`,
    (m, ctx) => {
      const value = orig(m, ctx, 1);
      if (isReserved(value)) return null;
      const known = ctx.repos.get(value.toLowerCase());
      return { criteria: [{ kind: "repo", repo: known ?? value, known: !!known }] };
    },
  ),

  // Names, paths, extensions.
  rule("\"([^\"]+)\"|“([^”]+)”|'([^']+)'", (m, ctx) => {
    const g = m[1] !== undefined ? 1 : m[2] !== undefined ? 2 : 3;
    const phrase = orig(m, ctx, g).trim();
    return phrase ? { criteria: [{ kind: "text", words: [phrase] }] } : {};
  }),
  rule(
    `(?:genaamd|named|called|heet|met\\s+(?:de\\s+)?naam|with\\s+(?:the\\s+)?name|bestandsnaam|filename|naam|name)\\s*[:=]?\\s*${VALUE}`,
    (m, ctx) => {
      const value = unquote(orig(m, ctx, 1));
      return isReserved(value) ? null : { criteria: [{ kind: "name", pattern: value }] };
    },
  ),
  rule(
    "(?:(?:in|onder|under)\\s+(?:de\\s+|het\\s+|the\\s+)?)?(?:pad|path|map|folder|directory|dir)\\s*[:=]?\\s*([^\\s,;]+)",
    (m, ctx) => {
      const value = orig(m, ctx, 1);
      return isReserved(value) ? null : { criteria: [{ kind: "path", pattern: value }] };
    },
  ),
  rule(`\\*?\\.(?!net${END})([a-z0-9]{1,12}(?:\\.[a-z0-9]{1,4})?)${FILE_NOUN}?`, (m) => ({
    criteria: [{ kind: "name", pattern: `*.${m[1]}` }],
  })),
  rule(`(${alt(Object.keys(EXT_WORDS))})${FILE_NOUN}?`, (m) => ({
    criteria: [{ kind: "name", pattern: `*.${EXT_WORDS[m[1]]}` }],
  })),
  rule(`([a-z0-9]{1,10})${FILE_NOUN}`, (m) =>
    FORMAT_BY_WORD.has(m[1]) || STOPWORDS.has(m[1]) ? null : { criteria: [{ kind: "name", pattern: `*.${m[1]}` }] },
  ),

  // Formats.
  rule(
    `(${alt(FORMATS.flatMap((f) => f.words))})(?:[-\\s](?:packages?|pakketten|pakket|images?|charts?|modules?|modellen|models?))?`,
    (m) => {
      const f = FORMAT_BY_WORD.get(m[1].replace(/\s+/g, " "));
      return f ? { criteria: [{ kind: "format", group: f.group, ids: f.ids }] } : null;
    },
  ),
  rule("(go|r)[-\\s](?:packages?|pakketten|pakket|modules?|modulen)", (m) => {
    const f = m[1] === "go" ? FORMATS.find((x) => x.group === "go") : FORMATS.find((x) => x.group === "cran");
    return f ? { criteria: [{ kind: "format", group: f.group, ids: f.ids }] } : null;
  }),

  // `in <repository>`: after the dates, paths and formats that also follow "in".
  rule("(?:in|uit)\\s+([\\p{L}\\p{N}_][\\p{L}\\p{N}_.-]*)", (m, ctx) => {
    const value = orig(m, ctx, 1);
    const key = value.toLowerCase();
    if (isReserved(value) || FORMAT_BY_WORD.has(key) || EXT_WORDS[key] || /^\\d+$/.test(key)) return null;
    const known = ctx.repos.get(key);
    return { criteria: [{ kind: "repo", repo: known ?? value, known: !!known }] };
  }),

  // Docker reference `image:tag`.
  rule("([a-z0-9][\\w./-]*):([\\w][\\w.-]*)", (m, ctx) => {
    if (/^(https?|license|licentie|tag|repo|name|naam|path|pad|\\d+)$/.test(m[1])) return null;
    const image = orig(m, ctx, 1).split("/").pop() ?? "";
    return {
      criteria: [
        { kind: "text", words: [image] },
        { kind: "tag", tag: orig(m, ctx, 2) },
      ],
    };
  }),

  // Which date a period applies to.
  rule(`(${FIELD_MODIFIED})`, () => ({ field: "modified" })),
  rule(`(${FIELD_DOWNLOADED})`, () => ({ field: "downloaded" })),
  rule(`(${FIELD_CREATED})`, () => ({ field: "created" })),
];

// ---------------------------------------------------------------------------
// Parser

const SEPARATOR = /[\s,;!]+/y;
const WORD = /[^\s,;!]+/y;

/** Reads a question into criteria. Pure: the clock and the known repositories come in `options`. */
export function parseNatural(text: string, options: ParseOptions = {}): NlParse {
  const now = options.now ?? new Date();
  const lower = text.toLowerCase();
  // The rules match the lowercased text and slice values from the original: lengths must agree.
  const source = lower.length === text.length ? text : lower;
  const ctx: Ctx = {
    text: source,
    now,
    repos: new Map((options.repos ?? []).map((k) => [k.toLowerCase(), k])),
    fields: [],
  };
  const found: { c: NlCriterion; span: NlSpan }[] = [];
  const problems: NlProblem[] = [];
  let run: { words: string[]; span: NlSpan } | undefined;
  const flush = () => {
    if (run) found.push({ c: { kind: "text", words: run.words }, span: run.span });
    run = undefined;
  };

  let i = 0;
  while (i < lower.length) {
    SEPARATOR.lastIndex = i;
    if (SEPARATOR.exec(lower)) {
      i = SEPARATOR.lastIndex;
      continue;
    }
    // A known repository key as a whole word (before the rules split `pypi-local` into a format).
    WORD.lastIndex = i;
    const whole = WORD.exec(lower)?.[0].replace(/[?.:)]+$/, "");
    const known = whole ? ctx.repos.get(whole) : undefined;
    if (whole && known) {
      flush();
      found.push({ c: { kind: "repo", repo: known, known: true }, span: [i, i + whole.length] });
      i += whole.length;
      continue;
    }
    let matched = false;
    for (const r of RULES) {
      r.re.lastIndex = i;
      const m = r.re.exec(lower);
      if (!m || m[0].length === 0) continue;
      const hit = r.make(m, ctx, i);
      if (!hit) continue;
      const span: NlSpan = [i, i + m[0].length];
      if (hit.criteria?.length) {
        flush();
        for (const c of hit.criteria) found.push({ c, span });
      }
      if (hit.problem) {
        flush();
        problems.push(hit.problem);
      }
      if (hit.field) ctx.fields.push({ at: i, field: hit.field });
      i = span[1];
      matched = true;
      break;
    }
    if (matched) continue;

    WORD.lastIndex = i;
    const w = WORD.exec(lower);
    if (!w) break;
    const start = i;
    i = WORD.lastIndex;
    // A trailing `?`/`.`/`:` is punctuation, unless the word is a wildcard pattern.
    let word = source.slice(start, i);
    if (!word.includes("*")) word = word.replace(/[?.:)]+$/, "");
    word = word.replace(/^[(]+/, "");
    const key = word.toLowerCase();
    if (!/[\p{L}\p{N}*]/u.test(word) || STOPWORDS.has(key)) {
      flush();
      continue;
    }
    const span: NlSpan = [start, start + source.slice(start, i).indexOf(word) + word.length];
    const repo = ctx.repos.get(key);
    if (repo) {
      flush();
      found.push({ c: { kind: "repo", repo, known: true }, span });
    } else if (word.includes("/")) {
      flush();
      found.push({ c: { kind: "path", pattern: word }, span });
    } else if (/[*?]/.test(word)) {
      flush();
      found.push({ c: { kind: "name", pattern: word }, span });
    } else if (run) {
      run.words.push(word);
      run.span = [run.span[0], span[1]];
    } else run = { words: [word], span };
  }
  flush();

  // Each period applies to the date the nearest field word names (the preceding one first).
  for (const f of found) {
    if (f.c.kind !== "date") continue;
    const before = ctx.fields.filter((x) => x.at < f.span[0]).pop();
    const after = ctx.fields.find((x) => x.at >= f.span[1]);
    const field = (before ?? after)?.field ?? "created";
    f.c = { ...f.c, field };
  }
  return { text, criteria: merge(found), problems };
}

/** One criterion per format, size, sort and limit; repeated ones join their spans. */
function merge(found: { c: NlCriterion; span: NlSpan }[]): NlItem[] {
  const out: NlItem[] = [];
  const same = (a: NlCriterion, b: NlCriterion) =>
    a.kind === b.kind &&
    (a.kind === "size" ||
      a.kind === "sort" ||
      a.kind === "limit" ||
      (a.kind === "format" && b.kind === "format" && a.group === b.group) ||
      (a.kind === "repo" && b.kind === "repo" && a.repo === b.repo) ||
      (a.kind === "tag" && b.kind === "tag" && a.tag === b.tag));
  for (const { c, span } of found) {
    const at = out.findIndex((o) => same(o, c));
    if (at < 0) {
      out.push({ ...c, spans: [span] } as NlItem);
      continue;
    }
    const prev = out[at];
    const spans = prev.spans.some((s) => s[0] === span[0]) ? prev.spans : [...prev.spans, span];
    // Later wins for sort and limit; sizes combine their bounds.
    const next =
      prev.kind === "size" && c.kind === "size" ? { ...prev, min: c.min ?? prev.min, max: c.max ?? prev.max } : c;
    out[at] = { ...next, spans } as NlItem;
  }
  return out;
}

/** Whether a question yielded anything to search for (sort and limit alone do not). */
export function understood(parse: NlParse): boolean {
  return parse.criteria.some((c) => c.kind !== "sort" && c.kind !== "limit");
}

/** The question without the words of the given spans (to remove one criterion). */
export function removeSpans(text: string, spans: NlSpan[]): string {
  const sorted = [...spans].sort((a, b) => b[0] - a[0]);
  let out = text;
  for (const [a, b] of sorted) out = `${out.slice(0, a)} ${out.slice(b)}`;
  return out
    .replace(/\s+/g, " ")
    .replace(/\s+([,;.?!])/g, "$1")
    .replace(/^[\s,;]+|[\s,;]+$/g, "");
}

// ---------------------------------------------------------------------------
// Describing criteria (chips)

type T = (key: MessageKey, vars?: Record<string, string | number>) => string;

function describeRange(range: DateRange, t: T, locale: string): string {
  switch (range.kind) {
    case "today":
      return t("search.nl.range.today");
    case "yesterday":
      return t("search.nl.range.yesterday");
    case "last": {
      const one = range.amount === 1;
      const key = `search.nl.range.${range.unit}${one ? "" : "s"}` as MessageKey;
      return t(key, { n: range.amount });
    }
    case "this":
      return t(
        range.unit === "week"
          ? "search.nl.range.thisWeek"
          : range.unit === "month"
            ? "search.nl.range.thisMonth"
            : "search.nl.range.thisYear",
      );
    case "since":
      return t("search.nl.range.since", { date: range.date });
    case "after":
      return t("search.nl.range.after", { date: range.date });
    case "before":
      return t("search.nl.range.before", { date: range.date });
    case "on":
      return t("search.nl.range.on", { date: range.date });
    case "between":
      return t("search.nl.range.between", { from: range.from, to: range.to });
    case "month":
      return new Date(range.year, range.month - 1, 1).toLocaleDateString(locale, { month: "long", year: "numeric" });
    case "year":
      return String(range.year);
  }
}

const OP_SYMBOL: Record<CountOp, string> = { gt: ">", gte: "≥", lt: "<", lte: "≤" };

/** The chip text of one criterion. */
export function describeCriterion(c: NlCriterion, t: T, locale: string): string {
  switch (c.kind) {
    case "format":
      return t("search.nl.chip.format", { value: formatLabel(c.group) });
    case "repo":
      return t(c.known ? "search.nl.chip.repo" : "search.nl.chip.repoLike", { value: c.repo });
    case "text":
      return t("search.nl.chip.text", { value: c.words.join(", ") });
    case "name":
      return t("search.nl.chip.name", { value: c.pattern });
    case "path":
      return t("search.nl.chip.path", { value: c.pattern });
    case "size":
      if (c.min && c.max) return t("search.nl.chip.sizeRange", { min: c.min.text, max: c.max.text });
      if (c.min) return t("search.nl.chip.size", { op: c.min.strict ? ">" : "≥", size: c.min.text });
      return t("search.nl.chip.size", { op: c.max?.strict ? "<" : "≤", size: c.max?.text ?? "" });
    case "date":
      return t(`search.nl.chip.date.${c.field}`, { range: describeRange(c.range, t, locale) });
    case "user":
      return t("search.nl.chip.user", { value: c.user });
    case "prop":
      return t("search.adv.chip.prop", { key: c.key, value: c.value });
    case "license":
      return t("search.nl.chip.license", { value: c.license });
    case "tag":
      return t("search.nl.chip.tag", { value: c.tag });
    case "downloads":
      return c.op === "none"
        ? t("search.nl.chip.noDownloads")
        : t("search.nl.chip.downloads", { op: OP_SYMBOL[c.op], count: c.count });
    case "unused":
      return t("search.nl.chip.unused", { range: describeRange(c.range, t, locale) });
    case "sort":
      return t(`search.nl.chip.sort.${c.by}.${c.desc ? "desc" : "asc"}`);
    case "limit":
      return t("search.nl.chip.limit", { count: Math.min(c.count, MAX_LIMIT) });
  }
}

export function describeProblem(p: NlProblem, t: T): string {
  return t(p.kind === "size" ? "search.nl.problem.size" : "search.nl.problem.date", { text: p.text });
}

// ---------------------------------------------------------------------------
// Compiling to AQL

/** A repository as the repository list returns it. */
export type RepoInfo = { key: string; type?: string; packageType?: string };

export type CompileContext = {
  /** Repositories the caller can see (needed to resolve formats). */
  repos?: RepoInfo[];
  /** Repositories the search may cover (`undefined`: all): repository filter and header project. */
  scope?: string[];
};

export type Compiled =
  | { status: "ok"; aql: string; limit: number; explicitLimit: boolean }
  | { status: "notUnderstood" }
  /** No repository of the asked formats (within the scope). */
  | { status: "noRepos"; formats: string[] }
  | { status: "outOfScope" };

type Json = Record<string, unknown>;

/** Spellings to try: AQL `$match` is case-sensitive. */
function variants(s: string): string[] {
  const lower = s.toLowerCase();
  return [...new Set([s, lower, lower.charAt(0).toUpperCase() + lower.slice(1), s.toUpperCase()])];
}
const contains = (s: string) => (/[*?]/.test(s) ? s : `*${s}*`);
function anyOf(clauses: Json[]): Json {
  return clauses.length === 1 ? clauses[0] : { $or: clauses };
}
function matchAny(fields: string[], pattern: string): Json {
  return anyOf(fields.flatMap((f) => variants(pattern).map((v) => ({ [f]: { $match: contains(v) } }))));
}

/** The repositories the format, repository and scope criteria leave, as keys or key patterns. */
function repoClause(parse: NlParse, ctx: CompileContext): { clause?: Json; status?: Compiled } {
  const formats = parse.criteria.filter((c) => c.kind === "format");
  const repos = parse.criteria.filter((c) => c.kind === "repo");
  const known = repos.filter((r) => r.known).map((r) => r.repo);
  const patterns = repos.filter((r) => !r.known).map((r) => r.repo);
  let keys: string[] | undefined = known.length ? known : undefined;
  if (formats.length) {
    const ids = new Set(formats.flatMap((f) => f.ids));
    const ofFormat = (ctx.repos ?? [])
      .filter((r) => r.type?.toUpperCase() !== "VIRTUAL" && ids.has((r.packageType ?? "").toLowerCase()))
      .map((r) => r.key);
    keys = keys ? keys.filter((k) => ofFormat.includes(k)) : ofFormat;
    if (keys.length === 0 && !known.length)
      return { status: { status: "noRepos", formats: formats.map((f) => f.group) } };
  }
  if (ctx.scope) {
    if (ctx.scope.length === 0) return { status: { status: "outOfScope" } };
    keys = keys ? keys.filter((k) => ctx.scope?.includes(k)) : ctx.scope;
  }
  if (keys && keys.length === 0)
    return {
      status: formats.length ? { status: "noRepos", formats: formats.map((f) => f.group) } : { status: "outOfScope" },
    };
  const clauses: Json[] = [];
  if (keys) clauses.push(anyOf([...new Set(keys)].map((k) => ({ repo: k }))));
  if (patterns.length) clauses.push(anyOf(patterns.map((p) => matchAny(["repo"], p))));
  return { clause: clauses.length === 0 ? undefined : clauses.length === 1 ? clauses[0] : { $and: clauses } };
}

/** The criteria as one `items.find(...)` query; the shown columns are always included. */
export function toAql(parse: NlParse, ctx: CompileContext = {}): Compiled {
  if (!understood(parse)) return { status: "notUnderstood" };
  const { clause, status } = repoClause(parse, ctx);
  if (status) return status;
  const and: Json[] = [{ type: "file" }];
  if (clause) and.push(clause);
  const docker = parse.criteria.some((c) => c.kind === "format" && c.group === "docker");
  const otherFormat = parse.criteria.some((c) => c.kind === "format" && c.group !== "docker");
  for (const c of parse.criteria) {
    switch (c.kind) {
      case "text":
        for (const w of c.words) and.push(matchAny(["name", "path"], w));
        break;
      case "name":
        and.push(matchAny(["name"], c.pattern));
        break;
      case "path":
        and.push(matchAny(["path"], c.pattern.replace(/^\/+|\/+$/g, "")));
        break;
      case "size": {
        const ops: Json = {};
        if (c.min) ops[c.min.strict ? "$gt" : "$gte"] = c.min.bytes;
        if (c.max) ops[c.max.strict ? "$lt" : "$lte"] = c.max.bytes;
        and.push({ size: ops });
        break;
      }
      case "date": {
        const field = c.field === "downloaded" ? "stat.downloaded" : c.field;
        const ops: Json = {};
        if (c.from) ops.$gte = c.from;
        if (c.to) ops.$lt = c.to;
        and.push({ [field]: ops });
        break;
      }
      case "user":
        and.push(anyOf(variants(c.user).map((u) => ({ created_by: u }))));
        break;
      case "prop":
        and.push({ [`@${c.key}`]: /[*?]/.test(c.value) ? { $match: c.value } : c.value });
        break;
      case "license":
        and.push(matchAny(["@license"], c.license));
        break;
      case "tag":
        // Container images: one `manifest.json` per tag folder `<image>/<tag>`.
        and.push({ $or: [{ path: c.tag }, { path: { $match: `*/${c.tag}` } }] });
        if (docker || !otherFormat) and.push({ name: "manifest.json" });
        break;
      case "downloads":
        and.push({ "stat.downloads": c.op === "none" ? { $eq: null } : { [`$${c.op}`]: c.count } });
        break;
      case "unused":
        and.push({ $or: [{ "stat.downloaded": { $lt: c.since } }, { "stat.downloads": { $eq: null } }] });
        break;
      case "format":
      case "repo":
      case "sort":
      case "limit":
        break;
    }
  }
  const sort = parse.criteria.filter((c) => c.kind === "sort").pop() ?? { by: "created", desc: true };
  const limitItem = parse.criteria.filter((c) => c.kind === "limit").pop();
  const limit = Math.min(Math.max(limitItem?.count ?? DEFAULT_LIMIT, 1), MAX_LIMIT);
  const criteria = and.length === 1 ? and[0] : { $and: and };
  const aql =
    `items.find(${JSON.stringify(criteria)})` +
    `.include("repo","path","name","size","created","modified","created_by")` +
    `.sort(${JSON.stringify({ [sort.desc ? "$desc" : "$asc"]: [sort.by] })})` +
    `.limit(${limit})`;
  return { status: "ok", aql, limit, explicitLimit: !!limitItem };
}

// ---------------------------------------------------------------------------
// Advanced search

/**
 * The same criteria as one advanced-search form, when they fit one exactly:
 * only properties (a license is a `license` property), only one period, or
 * only "not downloaded since", optionally in one known repository (the
 * page's repository filter). Sort and limit are left behind.
 */
export function toAdvanced(parse: NlParse): { query: AdvancedQuery; repo?: string } | undefined {
  const rest = parse.criteria.filter((c) => c.kind !== "sort" && c.kind !== "limit");
  const repos = rest.filter((c) => c.kind === "repo");
  if (repos.length > 1 || repos.some((r) => !r.known)) return undefined;
  const repo = repos[0]?.repo;
  const own = rest.filter((c) => c.kind !== "repo");
  if (own.length === 0) return undefined;
  if (own.every((c) => c.kind === "prop" || c.kind === "license")) {
    const props = own.map(
      (c) => (c.kind === "prop" ? [c.key, c.value] : ["license", c.license.toLowerCase()]) as [string, string],
    );
    if (new Set(props.map(([k]) => k)).size !== props.length) return undefined;
    return { query: { kind: "prop", props }, repo };
  }
  if (own.length !== 1) return undefined;
  const [c] = own;
  if (c.kind === "date") {
    const day = (iso: string | undefined, end: boolean) =>
      iso ? ymd(new Date(new Date(iso).getTime() - (end ? 1 : 0))) : undefined;
    return { query: { kind: "dates", field: c.field, from: day(c.from, false), to: day(c.to, true) }, repo };
  }
  if (c.kind === "unused") return { query: { kind: "usage", since: ymd(new Date(c.since)) }, repo };
  return undefined;
}

// ---------------------------------------------------------------------------
// Results

export type AqlItemRow = {
  repo?: string;
  path?: string;
  name?: string;
  size?: number | string;
  created?: string;
  modified?: string;
  created_by?: string;
};
export type NaturalRow = ArtifactRow & { created?: string; createdBy?: string };

/** AQL rows (`path` is the folder, `.` at the root) as result-table rows, in the order the query sorted them. */
export function aqlRows(rows: AqlItemRow[]): NaturalRow[] {
  return rows.flatMap((r) => {
    if (!r.repo || !r.name) return [];
    const folder = !r.path || r.path === "." ? "" : r.path.replace(/^\/+|\/+$/g, "");
    const path = folder ? `${folder}/${r.name}` : r.name;
    const size = r.size === undefined || r.size === "" ? undefined : Number(r.size);
    return [
      {
        id: `${r.repo}/${path}`,
        repo: r.repo,
        path,
        name: r.name,
        folder,
        size: size !== undefined && Number.isFinite(size) ? size : undefined,
        modified: r.modified ?? r.created,
        created: r.created,
        createdBy: r.created_by,
      },
    ];
  });
}
