import { describe, expect, it } from "vitest";
import { format } from "../i18n/i18n";
import { en, nl, type MessageKey } from "../i18n/messages";
import {
  aqlRows,
  DEFAULT_LIMIT,
  describeCriterion,
  describeProblem,
  MAX_LIMIT,
  parseNatural,
  readDate,
  removeSpans,
  shiftBack,
  toAdvanced,
  toAql,
  understood,
  type NlCriterion,
  type NlParse,
  type RepoInfo,
} from "./naturalQuery";

// Thursday 17 December 2026, 14:30 local time: every relative date counts back from here.
const NOW = new Date(2026, 11, 17, 14, 30);
const local = (y: number, m: number, d: number, h = 0, min = 0) => new Date(y, m - 1, d, h, min).toISOString();
const MB = 1024 ** 2;

const parse = (text: string, repos?: string[]) => parseNatural(text, { now: NOW, repos });
/** The criteria without their spans. */
const crit = (text: string, repos?: string[]): NlCriterion[] =>
  parse(text, repos).criteria.map(({ spans: _s, ...c }) => c as NlCriterion);
const chips = (text: string, locale: "en" | "nl" = "en", repos?: string[]) => {
  const t = (k: MessageKey, v?: Record<string, string | number>) => format((locale === "en" ? en : nl)[k], v);
  return parse(text, repos).criteria.map((c) => describeCriterion(c, t, locale));
};
/** The `items.find(...)` criteria object of a compiled query. */
const findOf = (aql: string) => JSON.parse(/^items\.find\((.*)\)\.include\(/.exec(aql)?.[1] ?? "null");

const REPOS: RepoInfo[] = [
  { key: "pypi-local", type: "LOCAL", packageType: "Pypi" },
  { key: "pypi-remote", type: "REMOTE", packageType: "pypi" },
  { key: "pypi-virtual", type: "VIRTUAL", packageType: "pypi" },
  { key: "npm-remote", type: "REMOTE", packageType: "npm" },
  { key: "docker-local", type: "LOCAL", packageType: "Docker" },
  { key: "studio-docker", type: "LOCAL", packageType: "docker" },
  { key: "hf-models", type: "LOCAL", packageType: "HuggingFaceML" },
  { key: "libs-release-local", type: "LOCAL", packageType: "maven" },
];

describe("natural-language parser: the questions on the search page", () => {
  it("reads 'python packages groter dan 10 MB van vorige week'", () => {
    expect(crit("python packages groter dan 10 MB van vorige week")).toEqual([
      { kind: "format", group: "pypi", ids: ["pypi"] },
      { kind: "size", min: { bytes: 10 * MB, text: "10 MB", strict: true } },
      {
        kind: "date",
        field: "created",
        range: { kind: "last", amount: 7, unit: "day" },
        from: local(2026, 12, 10, 14, 30),
        to: undefined,
      },
    ]);
    expect(chips("python packages groter dan 10 MB van vorige week")).toEqual([
      "Format: PyPI",
      "Size > 10 MB",
      "Uploaded: last 7 days",
    ]);
    expect(chips("python packages groter dan 10 MB van vorige week", "nl")).toEqual([
      "Formaat: PyPI",
      "Grootte > 10 MB",
      "Geüpload: afgelopen 7 dagen",
    ]);
  });

  it("reads 'docker images in studio tagged latest' (both languages)", () => {
    const expected = [
      { kind: "format", group: "docker", ids: ["docker", "oci"] },
      { kind: "repo", repo: "studio", known: false },
      { kind: "tag", tag: "latest" },
    ];
    expect(crit("docker images in studio tagged latest")).toEqual(expected);
    expect(crit("docker images in studio getagd latest")).toEqual(expected);
    // "docker" and "images" name one format: one criterion.
    expect(parse("docker images").criteria).toHaveLength(1);
  });

  it("reads 'npm packages uploaded by leon this month'", () => {
    const expected = [
      { kind: "format", group: "npm", ids: ["npm"] },
      { kind: "user", user: "leon" },
      {
        kind: "date",
        field: "created",
        range: { kind: "this", unit: "month" },
        from: local(2026, 12, 1),
        to: undefined,
      },
    ];
    expect(crit("npm packages uploaded by leon this month")).toEqual(expected);
    expect(crit("npm-pakketten geüpload door leon deze maand")).toEqual(expected);
  });

  it("reads 'modellen met licentie apache' and 'artifacts in repo libs-release zonder downloads'", () => {
    expect(crit("modellen met licentie apache")).toEqual([
      { kind: "format", group: "models", ids: ["huggingfaceml", "machinelearning"] },
      { kind: "license", license: "apache" },
    ]);
    expect(crit("models with license Apache-2.0")).toEqual([
      { kind: "format", group: "models", ids: ["huggingfaceml", "machinelearning"] },
      { kind: "license", license: "Apache-2.0" },
    ]);
    expect(crit("artifacts in repo libs-release zonder downloads")).toEqual([
      { kind: "repo", repo: "libs-release", known: false },
      { kind: "downloads", op: "none", count: 0 },
    ]);
    expect(crit("artefacten in repo libs-release-local without downloads", ["libs-release-local"])).toEqual([
      { kind: "repo", repo: "libs-release-local", known: true },
      { kind: "downloads", op: "none", count: 0 },
    ]);
  });
});

describe("natural-language parser: criteria", () => {
  it("knows formats by their synonyms", () => {
    const group = (text: string) => crit(text).map((c) => (c.kind === "format" ? c.group : c.kind));
    expect(group("pip packages")).toEqual(["pypi"]);
    expect(group("javascript")).toEqual(["npm"]);
    expect(group("container images")).toEqual(["docker"]);
    expect(group("helm charts")).toEqual(["helm"]);
    expect(group("go modules")).toEqual(["go"]);
    expect(group("r packages")).toEqual(["cran"]);
    expect(group(".net packages")).toEqual(["nuget"]);
    expect(group("rust crates")).toEqual(["cargo"]);
    expect(group("java")).toEqual(["maven"]);
    expect(group("hugging face")).toEqual(["models"]);
    expect(group("npm of pypi")).toEqual(["npm", "pypi"]);
    // "go" on its own is an ordinary word.
    expect(crit("go")).toEqual([{ kind: "text", words: ["go"] }]);
  });

  it("reads sizes with units, decimal commas and bounds", () => {
    const size = (text: string) => crit(text).find((c) => c.kind === "size");
    expect(size("kleiner dan 500 kb")).toEqual({
      kind: "size",
      max: { bytes: 500 * 1024, text: "500 KB", strict: true },
    });
    expect(size("at least 2gb")).toEqual({ kind: "size", min: { bytes: 2 * 1024 ** 3, text: "2 GB", strict: false } });
    expect(size("groter dan 1,5 GB")).toEqual({
      kind: "size",
      min: { bytes: 1.5 * 1024 ** 3, text: "1.5 GB", strict: true },
    });
    expect(size("larger than 1.5 gigabytes")?.min?.bytes).toBe(1.5 * 1024 ** 3);
    expect(size("> 1GB")).toEqual({ kind: "size", min: { bytes: 1024 ** 3, text: "1 GB", strict: true } });
    expect(size("size <= 100 KiB")).toEqual({
      kind: "size",
      max: { bytes: 100 * 1024, text: "100 KB", strict: false },
    });
    expect(size("onder 300 bytes")).toEqual({ kind: "size", max: { bytes: 300, text: "300 B", strict: true } });
    expect(size("tussen 1 en 5 MB")).toEqual({
      kind: "size",
      min: { bytes: MB, text: "1 MB", strict: false },
      max: { bytes: 5 * MB, text: "5 MB", strict: false },
    });
    expect(size("between 5 MB and 1 MB")?.min?.bytes).toBe(MB);
    // Two bounds in one question make one size criterion.
    expect(crit("groter dan 1 MB en kleiner dan 2 TB")).toEqual([
      {
        kind: "size",
        min: { bytes: MB, text: "1 MB", strict: true },
        max: { bytes: 2 * 1024 ** 4, text: "2 TB", strict: true },
      },
    ]);
    expect(chips("between 1 and 5 mb")).toEqual(["Size 1 MB – 5 MB"]);
  });

  it("reads relative periods against the clock", () => {
    const date = (text: string) => crit(text).find((c) => c.kind === "date");
    expect(date("today")).toMatchObject({ range: { kind: "today" }, from: local(2026, 12, 17), to: undefined });
    expect(date("gisteren")).toMatchObject({
      range: { kind: "yesterday" },
      from: local(2026, 12, 16),
      to: local(2026, 12, 17),
    });
    expect(date("eergisteren")).toMatchObject({ range: { kind: "on", date: "2026-12-15" } });
    expect(date("last week")).toMatchObject({
      range: { kind: "last", amount: 7, unit: "day" },
      from: local(2026, 12, 10, 14, 30),
    });
    expect(date("in de afgelopen twee weken")).toMatchObject({ range: { kind: "last", amount: 14, unit: "day" } });
    expect(date("past 3 months")).toMatchObject({
      range: { kind: "last", amount: 3, unit: "month" },
      from: local(2026, 9, 17, 14, 30),
    });
    expect(date("afgelopen 24 uur")).toMatchObject({
      range: { kind: "last", amount: 24, unit: "hour" },
      from: local(2026, 12, 16, 14, 30),
    });
    expect(date("vorig jaar")).toMatchObject({
      range: { kind: "last", amount: 1, unit: "year" },
      from: local(2025, 12, 17, 14, 30),
    });
    expect(date("this week")).toMatchObject({ range: { kind: "this", unit: "week" }, from: local(2026, 12, 14) });
    expect(date("dit jaar")).toMatchObject({ range: { kind: "this", unit: "year" }, from: local(2026, 1, 1) });
    expect(date("ouder dan een jaar")).toMatchObject({
      range: { kind: "before", date: "2025-12-17" },
      to: local(2025, 12, 17),
    });
  });

  it("reads absolute dates, months and years", () => {
    const date = (text: string) => crit(text).find((c) => c.kind === "date");
    expect(date("since 2026-11-01")).toMatchObject({
      range: { kind: "since", date: "2026-11-01" },
      from: local(2026, 11, 1),
      to: undefined,
    });
    expect(date("sinds 1 november")).toMatchObject({ range: { kind: "since", date: "2026-11-01" } });
    // Without a year: the most recent such day up to today.
    expect(date("sinds 31 december")).toMatchObject({ range: { kind: "since", date: "2025-12-31" } });
    expect(date("since november")).toMatchObject({ range: { kind: "since", date: "2026-11-01" } });
    expect(date("since 2025")).toMatchObject({ range: { kind: "since", date: "2025-01-01" } });
    expect(date("after 2026-11-30")).toMatchObject({ from: local(2026, 12, 1) });
    expect(date("vóór 1 jan")).toMatchObject({
      range: { kind: "before", date: "2026-01-01" },
      from: undefined,
      to: local(2026, 1, 1),
    });
    expect(date("on 2026-12-01")).toMatchObject({ from: local(2026, 12, 1), to: local(2026, 12, 2) });
    expect(date("1-11-2026")).toMatchObject({ range: { kind: "on", date: "2026-11-01" } });
    expect(date("november 5th, 2026")).toMatchObject({ range: { kind: "on", date: "2026-11-05" } });
    expect(date("in november")).toMatchObject({
      range: { kind: "month", year: 2026, month: 11 },
      from: local(2026, 11, 1),
      to: local(2026, 12, 1),
    });
    expect(date("in mei")).toMatchObject({ range: { kind: "month", year: 2026, month: 5 } });
    expect(date("maart 2024")).toMatchObject({ range: { kind: "month", year: 2024, month: 3 } });
    expect(date("in 2025")).toMatchObject({
      range: { kind: "year", year: 2025 },
      from: local(2025, 1, 1),
      to: local(2026, 1, 1),
    });
    expect(date("between 2026-12-10 and 2026-12-01")).toMatchObject({
      range: { kind: "between", from: "2026-12-01", to: "2026-12-10" },
      from: local(2026, 12, 1),
      to: local(2026, 12, 11),
    });
    expect(date("van 1 nov tot 15 nov 2026")).toMatchObject({
      range: { kind: "between", from: "2026-11-01", to: "2026-11-15" },
    });
    expect(chips("in november")).toEqual(["Uploaded: November 2026"]);
    expect(chips("since 2026-11-01", "nl")).toEqual(["Geüpload: sinds 2026-11-01"]);
  });

  it("applies a period to the date its field word names", () => {
    const field = (text: string) => crit(text).flatMap((c) => (c.kind === "date" ? [c.field] : []));
    expect(field("gewijzigd in november")).toEqual(["modified"]);
    expect(field("last week modified")).toEqual(["modified"]);
    expect(field("downloaded today")).toEqual(["downloaded"]);
    expect(field("published since last week")).toEqual(["created"]);
    expect(field("uploaded by leon this month")).toEqual(["created"]);
    expect(chips("downloaded today")).toEqual(["Last downloaded: today"]);
  });

  it("reads uploaders, properties, licenses and tags", () => {
    expect(crit("uploaded by user ci-bot")).toEqual([{ kind: "user", user: "ci-bot" }]);
    expect(crit("van gebruiker Jenkins")).toEqual([{ kind: "user", user: "Jenkins" }]);
    expect(crit("created_by=bob")).toEqual([{ kind: "user", user: "bob" }]);
    // A person may be called Jan: "by jan" is not January.
    expect(crit("by jan")).toEqual([{ kind: "user", user: "jan" }]);
    expect(crit("build.name=arsenal-backend qa.status=smoke")).toEqual([
      { kind: "prop", key: "build.name", value: "arsenal-backend" },
      { kind: "prop", key: "qa.status", value: "smoke" },
    ]);
    expect(crit('met property env="prod eu"')).toEqual([{ kind: "prop", key: "env", value: "prod eu" }]);
    expect(crit("license: MIT")).toEqual([{ kind: "license", license: "MIT" }]);
    expect(crit("MIT-licensed models")[0]).toEqual({ kind: "license", license: "MIT" });
    expect(crit("tag:latest")).toEqual([{ kind: "tag", tag: "latest" }]);
    expect(crit("nginx:1.25")).toEqual([
      { kind: "text", words: ["nginx"] },
      { kind: "tag", tag: "1.25" },
    ]);
  });

  it("reads download counts and unused artifacts", () => {
    expect(crit("0 downloads")).toEqual([{ kind: "downloads", op: "none", count: 0 }]);
    expect(crit("nooit gedownload")).toEqual([{ kind: "downloads", op: "none", count: 0 }]);
    expect(crit("100+ downloads")).toEqual([{ kind: "downloads", op: "gte", count: 100 }]);
    expect(crit("more than 100 downloads")).toEqual([{ kind: "downloads", op: "gt", count: 100 }]);
    expect(crit("minder dan 3 downloads")).toEqual([{ kind: "downloads", op: "lt", count: 3 }]);
    expect(crit("downloads >= 5")).toEqual([{ kind: "downloads", op: "gte", count: 5 }]);
    expect(crit("not downloaded since 2026-06-01")).toEqual([
      { kind: "unused", range: { kind: "since", date: "2026-06-01" }, since: local(2026, 6, 1) },
    ]);
    expect(crit("niet gedownload in de afgelopen 3 maanden")).toEqual([
      { kind: "unused", range: { kind: "last", amount: 3, unit: "month" }, since: local(2026, 9, 17, 14, 30) },
    ]);
  });

  it("reads names, paths, extensions and free words", () => {
    expect(crit("spring boot starter")).toEqual([{ kind: "text", words: ["spring", "boot", "starter"] }]);
    expect(crit('"my file.txt"')).toEqual([{ kind: "text", words: ["my file.txt"] }]);
    expect(crit("log4j*")).toEqual([{ kind: "name", pattern: "log4j*" }]);
    expect(crit("files named Foo")).toEqual([{ kind: "name", pattern: "Foo" }]);
    expect(crit("org/apache/")).toEqual([{ kind: "path", pattern: "org/apache/" }]);
    expect(crit("in folder com/acme")).toEqual([{ kind: "path", pattern: "com/acme" }]);
    expect(crit("*.tar.gz")).toEqual([{ kind: "name", pattern: "*.tar.gz" }]);
    expect(crit("jars")).toEqual([{ kind: "name", pattern: "*.jar" }]);
    expect(crit("python wheels")).toEqual([
      { kind: "format", group: "pypi", ids: ["pypi"] },
      { kind: "name", pattern: "*.whl" },
    ]);
    expect(crit("yaml-bestanden")).toEqual([{ kind: "name", pattern: "*.yaml" }]);
    // Filler words and question marks are not searched for.
    expect(crit("what python wheels were published since last week?").map((c) => c.kind)).toEqual([
      "format",
      "name",
      "date",
    ]);
  });

  it("knows repositories by key", () => {
    expect(crit("pypi-local", ["pypi-local"])).toEqual([{ kind: "repo", repo: "pypi-local", known: true }]);
    expect(crit("in PYPI-LOCAL", ["pypi-local"])).toEqual([{ kind: "repo", repo: "pypi-local", known: true }]);
    expect(crit("container images in pypi-local", ["pypi-local"])[1]).toEqual({
      kind: "repo",
      repo: "pypi-local",
      known: true,
    });
    // Without the repository list the same key is a format plus a word.
    expect(crit("in studio")).toEqual([{ kind: "repo", repo: "studio", known: false }]);
  });

  it("reads order and maximum", () => {
    expect(crit("10 grootste jars sinds 1 november")).toEqual([
      { kind: "limit", count: 10 },
      { kind: "sort", by: "size", desc: true },
      { kind: "name", pattern: "*.jar" },
      {
        kind: "date",
        field: "created",
        range: { kind: "since", date: "2026-11-01" },
        from: local(2026, 11, 1),
        to: undefined,
      },
    ]);
    expect(crit("top 20 kleinste")).toEqual([
      { kind: "limit", count: 20 },
      { kind: "sort", by: "size", desc: false },
    ]);
    expect(crit("laatste 5 uploads")).toEqual([
      { kind: "sort", by: "created", desc: true },
      { kind: "limit", count: 5 },
    ]);
    expect(crit("oldest 3")).toEqual([
      { kind: "sort", by: "created", desc: false },
      { kind: "limit", count: 3 },
    ]);
    expect(crit("gesorteerd op grootte oplopend")).toEqual([{ kind: "sort", by: "size", desc: false }]);
    expect(crit("sorted by name")).toEqual([{ kind: "sort", by: "name", desc: false }]);
    expect(crit("newest first, oldest first")).toEqual([{ kind: "sort", by: "created", desc: false }]);
    expect(crit("max 50 results")).toEqual([{ kind: "limit", count: 50 }]);
  });

  it("combines many criteria in one question", () => {
    expect(
      crit(
        "maven jars in libs-release-local larger than 1,5 GB uploaded between 1 nov and 15 nov 2026 with more than 100 downloads sorted by size",
        ["libs-release-local"],
      ).map((c) => c.kind),
    ).toEqual(["format", "name", "repo", "size", "date", "downloads", "sort"]);
  });
});

describe("natural-language parser: what it cannot read", () => {
  it("finds nothing in empty, filler and punctuation-only questions", () => {
    for (const text of ["", "   ", "show me all the", "???", "!!! ,,, ;;", "zoek alle bestanden"]) {
      const p = parse(text);
      expect(p.criteria, text).toEqual([]);
      expect(understood(p), text).toBe(false);
    }
    // Order and maximum alone do not say what to search for.
    expect(understood(parse("top 10 newest"))).toBe(false);
  });

  it("searches unknown words as names", () => {
    const p = parse("qwertyuiop asdf");
    expect(p.criteria.map(({ spans: _s, ...c }) => c)).toEqual([{ kind: "text", words: ["qwertyuiop", "asdf"] }]);
    expect(understood(p)).toBe(true);
  });

  it("reports sizes and dates it cannot read, and leaves them out", () => {
    const size = parse("groter dan banana");
    expect(size.criteria).toEqual([]);
    expect(size.problems).toEqual([{ kind: "size", text: "groter dan banana" }]);
    const date = parse("pypi since 2026-13-45");
    expect(date.criteria.map((c) => c.kind)).toEqual(["format"]);
    expect(date.problems).toEqual([{ kind: "date", text: "2026-13-45" }]);
    expect(parse("since 31-02-2026").problems).toEqual([{ kind: "date", text: "31-02-2026" }]);
    const t = (k: MessageKey, v?: Record<string, string | number>) => format(en[k], v);
    expect(describeProblem(size.problems[0], t)).toBe(
      "“groter dan banana” was skipped: no size recognised. Write it like “larger than 10 MB”.",
    );
  });
});

describe("natural-language helpers", () => {
  it("removes one criterion's words from the question", () => {
    const text = "python packages groter dan 10 MB van vorige week";
    const p = parse(text);
    expect(removeSpans(text, p.criteria[1].spans)).toBe("python packages van vorige week");
    expect(removeSpans(text, p.criteria[2].spans)).toBe("python packages groter dan 10 MB");
    // A criterion read twice ("docker" and "images") loses both.
    const twice = parse("docker images, and more docker");
    expect(removeSpans(twice.text, twice.criteria[0].spans)).toBe("and more");
  });

  it("reads dates and moves the clock back", () => {
    expect(readDate("2026-02-30", NOW)).toBeUndefined();
    expect(readDate("1 nov.", NOW)).toBe("2026-11-01");
    expect(readDate("dec 25", NOW)).toBe("2025-12-25");
    expect(readDate("tomorrow", NOW)).toBeUndefined();
    expect(shiftBack(new Date(2026, 2, 31, 12), 1, "month")).toEqual(new Date(2026, 1, 28, 12));
    expect(shiftBack(new Date(2024, 1, 29), 1, "year")).toEqual(new Date(2023, 1, 28));
  });
});

describe("natural-language criteria as AQL", () => {
  const aqlOf = (text: string, ctx: Parameters<typeof toAql>[1] = { repos: REPOS }) => {
    const c = toAql(
      parse(
        text,
        REPOS.map((r) => r.key),
      ),
      ctx,
    );
    if (c.status !== "ok") throw new Error(c.status);
    return c;
  };

  it("compiles the first example to one combined items query", () => {
    const c = aqlOf("python packages groter dan 10 MB van vorige week");
    expect(c.aql).toBe(
      `items.find(${JSON.stringify({
        $and: [
          { type: "file" },
          { $or: [{ repo: "pypi-local" }, { repo: "pypi-remote" }] },
          { size: { $gt: 10 * MB } },
          { created: { $gte: local(2026, 12, 10, 14, 30) } },
        ],
      })}).include("repo","path","name","size","created","modified","created_by").sort({"$desc":["created"]}).limit(${DEFAULT_LIMIT})`,
    );
    expect(c).toMatchObject({ limit: DEFAULT_LIMIT, explicitLimit: false });
  });

  it("compiles every kind of criterion", () => {
    expect(findOf(aqlOf("docker images in studio tagged latest").aql).$and).toEqual([
      { type: "file" },
      {
        $and: [
          { $or: [{ repo: "docker-local" }, { repo: "studio-docker" }] },
          {
            $or: [{ repo: { $match: "*studio*" } }, { repo: { $match: "*Studio*" } }, { repo: { $match: "*STUDIO*" } }],
          },
        ],
      },
      { $or: [{ path: "latest" }, { path: { $match: "*/latest" } }] },
      { name: "manifest.json" },
    ]);
    expect(findOf(aqlOf("npm packages uploaded by leon this month").aql).$and.slice(1)).toEqual([
      { repo: "npm-remote" },
      { $or: [{ created_by: "leon" }, { created_by: "Leon" }, { created_by: "LEON" }] },
      { created: { $gte: local(2026, 12, 1) } },
    ]);
    expect(findOf(aqlOf("modellen met licentie apache").aql).$and.slice(1)).toEqual([
      { repo: "hf-models" },
      {
        $or: [
          { "@license": { $match: "*apache*" } },
          { "@license": { $match: "*Apache*" } },
          { "@license": { $match: "*APACHE*" } },
        ],
      },
    ]);
    expect(findOf(aqlOf("artifacts in repo libs-release-local zonder downloads").aql).$and.slice(1)).toEqual([
      { repo: "libs-release-local" },
      { "stat.downloads": { $eq: null } },
    ]);
    expect(
      findOf(aqlOf("build.name=a* qa=ok more than 5 downloads not downloaded since 2026-06-01").aql).$and.slice(1),
    ).toEqual([
      { "@build.name": { $match: "a*" } },
      { "@qa": "ok" },
      { "stat.downloads": { $gt: 5 } },
      { $or: [{ "stat.downloaded": { $lt: local(2026, 6, 1) } }, { "stat.downloads": { $eq: null } }] },
    ]);
    expect(findOf(aqlOf("log4j* in folder org/apache/ tussen 1 en 5 MB gewijzigd gisteren").aql).$and.slice(1)).toEqual(
      [
        { $or: [{ name: { $match: "log4j*" } }, { name: { $match: "Log4j*" } }, { name: { $match: "LOG4J*" } }] },
        {
          $or: [
            { path: { $match: "*org/apache*" } },
            { path: { $match: "*Org/apache*" } },
            { path: { $match: "*ORG/APACHE*" } },
          ],
        },
        { size: { $gte: MB, $lte: 5 * MB } },
        { modified: { $gte: local(2026, 12, 16), $lt: local(2026, 12, 17) } },
      ],
    );
    expect(findOf(aqlOf("Spring downloaded today").aql).$and.slice(1)).toEqual([
      {
        $or: [
          { name: { $match: "*Spring*" } },
          { name: { $match: "*spring*" } },
          { name: { $match: "*SPRING*" } },
          { path: { $match: "*Spring*" } },
          { path: { $match: "*spring*" } },
          { path: { $match: "*SPRING*" } },
        ],
      },
      { "stat.downloaded": { $gte: local(2026, 12, 17) } },
    ]);
  });

  it("sorts and limits as asked, within bounds", () => {
    const c = aqlOf("10 grootste jars");
    expect(c.aql.endsWith('.sort({"$desc":["size"]}).limit(10)')).toBe(true);
    expect(c.explicitLimit).toBe(true);
    expect(aqlOf("jars sorted by name").aql.endsWith('.sort({"$asc":["name"]}).limit(500)')).toBe(true);
    expect(aqlOf("top 999999 jars").limit).toBe(MAX_LIMIT);
  });

  it("keeps the search inside the repository filter and header project", () => {
    expect(findOf(aqlOf("jars", { repos: REPOS, scope: ["libs-release-local"] }).aql).$and[1]).toEqual({
      repo: "libs-release-local",
    });
    expect(findOf(aqlOf("python", { repos: REPOS, scope: ["pypi-remote", "npm-remote"] }).aql).$and[1]).toEqual({
      repo: "pypi-remote",
    });
    expect(toAql(parse("python"), { repos: REPOS, scope: ["npm-remote"] })).toEqual({
      status: "noRepos",
      formats: ["pypi"],
    });
    expect(toAql(parse("jars"), { repos: REPOS, scope: [] })).toEqual({ status: "outOfScope" });
    expect(toAql(parse("jars in pypi-local", ["pypi-local"]), { repos: REPOS, scope: ["npm-remote"] })).toEqual({
      status: "outOfScope",
    });
  });

  it("reports formats without repositories and questions without criteria", () => {
    expect(toAql(parse("conan packages"), { repos: REPOS })).toEqual({ status: "noRepos", formats: ["conan"] });
    expect(toAql(parse("python"), {})).toEqual({ status: "noRepos", formats: ["pypi"] });
    expect(toAql(parse("show me everything"), { repos: REPOS })).toEqual({ status: "notUnderstood" });
    // A known repository of another format leaves nothing.
    expect(toAql(parse("npm in pypi-local", ["pypi-local"]), { repos: REPOS })).toEqual({
      status: "noRepos",
      formats: ["npm"],
    });
  });
});

describe("natural-language criteria in the advanced search", () => {
  const adv = (text: string, repos?: string[]) => toAdvanced(parse(text, repos) as NlParse);

  it("opens criteria that fit one form", () => {
    expect(adv("build.name=arsenal license apache")).toEqual({
      query: {
        kind: "prop",
        props: [
          ["build.name", "arsenal"],
          ["license", "apache"],
        ],
      },
      repo: undefined,
    });
    expect(adv("uploaded last week newest first")).toEqual({
      query: { kind: "dates", field: "created", from: "2026-12-10", to: undefined },
      repo: undefined,
    });
    expect(adv("gewijzigd in november")).toEqual({
      query: { kind: "dates", field: "modified", from: "2026-11-01", to: "2026-11-30" },
      repo: undefined,
    });
    expect(adv("not downloaded since 2026-06-01 in libs-release-local", ["libs-release-local"])).toEqual({
      query: { kind: "usage", since: "2026-06-01" },
      repo: "libs-release-local",
    });
  });

  it("leaves combined criteria to AQL", () => {
    expect(adv("python packages groter dan 10 MB van vorige week")).toBeUndefined();
    expect(adv("in studio since 2026-11-01")).toBeUndefined();
    expect(adv("a=1 a=2")).toBeUndefined();
    expect(adv("top 10")).toBeUndefined();
  });
});

describe("AQL rows as result rows", () => {
  it("joins folder and name and keeps the order", () => {
    expect(
      aqlRows([
        {
          repo: "r",
          path: "a/b",
          name: "x.jar",
          size: 12,
          created: "2026-12-01T00:00:00.000Z",
          modified: "2026-12-02T00:00:00.000Z",
          created_by: "leon",
        },
        { repo: "r", path: ".", name: "root.txt", size: "7" },
        { repo: "r", name: undefined },
      ]),
    ).toEqual([
      {
        id: "r/a/b/x.jar",
        repo: "r",
        path: "a/b/x.jar",
        name: "x.jar",
        folder: "a/b",
        size: 12,
        modified: "2026-12-02T00:00:00.000Z",
        created: "2026-12-01T00:00:00.000Z",
        createdBy: "leon",
      },
      {
        id: "r/root.txt",
        repo: "r",
        path: "root.txt",
        name: "root.txt",
        folder: "",
        size: 7,
        modified: undefined,
        created: undefined,
        createdBy: undefined,
      },
    ]);
  });
});
