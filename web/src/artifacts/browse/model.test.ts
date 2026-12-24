import { describe, expect, it } from "vitest";
import type { RepositorySummary, StorageTreeNode } from "../../api/types";
import {
  ALL_GROUP,
  compareBy,
  countClasses,
  crumbs,
  defaultSort,
  EMPTY_GROUP,
  filterRepos,
  folderRows,
  formatSort,
  groupRepos,
  isEmptyRepo,
  mergePages,
  parseScope,
  parseSort,
  scopeRepos,
  share,
  sortRows,
  type Row,
} from "./model";

const repo = (key: string, type: string, packageType: string): RepositorySummary => ({ key, type, packageType });
const node = (name: string, files: number, bytes: number, extra: Partial<StorageTreeNode> = {}): StorageTreeNode => ({
  name,
  files,
  bytes,
  stored: bytes,
  ...extra,
});

describe("repository groups", () => {
  const repos = [
    repo("docker-hosted", "LOCAL", "Docker"),
    repo("docker-hub", "REMOTE", "Docker"),
    repo("docker-group", "VIRTUAL", "Docker"),
    repo("tools", "LOCAL", "Generic"),
    repo("empty-local", "LOCAL", "Generic"),
    repo("pypi-hosted", "LOCAL", "Pypi"),
  ];
  const rollup = [
    node("docker-hosted", 54701, 11e12),
    node("docker-hub", 0, 0),
    node("docker-group", 0, 0),
    node("tools", 13, 18e9),
    node("empty-local", 0, 0),
    node("pypi-hosted", 27, 214e6),
  ];

  it("groups by package type, largest first, and folds empty local repositories into the last group", () => {
    const groups = groupRepos(repos, rollup, true, "Empty");
    expect(groups.map((g) => [g.label, g.repos.map((r) => r.repo.key)])).toEqual([
      ["Docker", ["docker-hosted", "docker-group", "docker-hub"]],
      ["Generic", ["tools"]],
      ["Pypi", ["pypi-hosted"]],
      ["Empty", ["empty-local"]],
    ]);
    expect(groups[3].id).toBe(EMPTY_GROUP);
    expect(groups[0]).toMatchObject({ bytes: 11e12, files: 54701 });
  });

  it("does not claim a remote or a virtual repository is empty", () => {
    const groups = groupRepos(repos, rollup, true, "Empty");
    const docker = groups[0].repos;
    const hub = docker.find((e) => e.repo.key === "docker-hub")!;
    const group = docker.find((e) => e.repo.key === "docker-group")!;
    expect(hub.figures).toBeUndefined();
    expect(group.figures).toBeUndefined();
    expect(isEmptyRepo(hub)).toBe(false);
    expect(isEmptyRepo(group)).toBe(false);
    // A remote whose cache the rollup does count keeps its figures.
    const counted = groupRepos([repos[1]], [node("docker-hub", 2, 10)], true, "Empty");
    expect(counted[0].repos[0].figures).toMatchObject({ files: 2, bytes: 10 });
  });

  it("keeps empty repositories in their type while filtering, and sorts by key without figures", () => {
    expect(groupRepos(repos, rollup, false, "Empty").some((g) => g.id === EMPTY_GROUP)).toBe(false);
    const plain = groupRepos(repos, undefined, true, "Empty");
    expect(plain.map((g) => g.label)).toEqual(["Docker", "Generic", "Pypi"]);
    expect(plain[1].repos.map((r) => r.repo.key)).toEqual(["empty-local", "tools"]);
    expect(plain[1].repos[0].figures).toBeUndefined();
  });
});

describe("tree order and filters", () => {
  const repos = [
    repo("docker-hosted", "LOCAL", "Docker"),
    repo("docker-hub", "REMOTE", "Docker"),
    repo("tools", "LOCAL", "Generic"),
    repo("empty-local", "LOCAL", "Generic"),
    repo("pypi-hosted", "LOCAL", "Pypi"),
  ];
  const rollup = [
    node("docker-hosted", 10, 11e12, { modified: "2026-12-01T00:00:00Z" }),
    node("docker-hub", 0, 0),
    node("tools", 900, 18e9, { modified: "2026-12-19T00:00:00Z" }),
    node("empty-local", 0, 0),
    node("pypi-hosted", 27, 214e6, { modified: "2026-11-01T00:00:00Z" }),
  ];
  const keys = (groups: ReturnType<typeof groupRepos>) => groups.flatMap((g) => g.repos.map((r) => r.repo.key));

  it("orders groups and repositories by the picked key, unknown figures last either way", () => {
    const byFiles = groupRepos(repos, rollup, true, "Empty", { sort: { key: "files", desc: true }, grouped: false, allLabel: "All" });
    expect(byFiles.map((g) => [g.id, g.label])).toEqual([[ALL_GROUP, "All"], [EMPTY_GROUP, "Empty"]]);
    expect(keys(byFiles)).toEqual(["tools", "pypi-hosted", "docker-hosted", "docker-hub", "empty-local"]);
    const bySmallest = groupRepos(repos, rollup, false, "Empty", { sort: { key: "bytes", desc: false }, grouped: false });
    expect(keys(bySmallest)).toEqual(["empty-local", "pypi-hosted", "tools", "docker-hosted", "docker-hub"]);
    const byName = groupRepos(repos, rollup, true, "Empty", { sort: { key: "name", desc: true } });
    expect(byName.map((g) => g.label)).toEqual(["Pypi", "Generic", "Docker", "Empty"]);
    expect(byName[2].repos.map((r) => r.repo.key)).toEqual(["docker-hub", "docker-hosted"]);
    const byChange = groupRepos(repos, rollup, true, "Empty", { sort: { key: "modified", desc: true } });
    expect(byChange.map((g) => g.label)).toEqual(["Generic", "Docker", "Pypi", "Empty"]);
    expect(byChange[0].modified).toBe("2026-12-19T00:00:00Z");
  });

  it("hides empty repositories on request, but never the one being browsed", () => {
    expect(keys(groupRepos(repos, rollup, true, "Empty", { hideEmpty: true }))).not.toContain("empty-local");
    const kept = groupRepos(repos, rollup, true, "Empty", { hideEmpty: true, keep: "empty-local" });
    expect(kept.some((g) => g.id === EMPTY_GROUP)).toBe(false);
    expect(kept.find((g) => g.label === "Generic")?.repos.map((r) => r.repo.key)).toEqual(["tools", "empty-local"]);
  });

  it("filters by name and class and counts the classes", () => {
    expect(filterRepos(repos, " DOCKER ", []).map((r) => r.key)).toEqual(["docker-hosted", "docker-hub"]);
    expect(filterRepos(repos, "", ["remote"]).map((r) => r.key)).toEqual(["docker-hub"]);
    expect(filterRepos(repos, "tools", ["remote"])).toEqual([]);
    expect(countClasses(repos)).toEqual({ local: 4, remote: 1, virtual: 0, federated: 0 });
  });

  it("writes the order to the URL and reads it back", () => {
    expect(formatSort({ key: "files", desc: true })).toBe("files-desc");
    expect(parseSort("name-asc")).toEqual({ key: "name", desc: false });
    expect(parseSort("size-desc")).toBeUndefined();
    expect(parseSort("name")).toBeUndefined();
    expect(parseSort(null)).toBeUndefined();
    const cmp = compareBy({ key: "bytes", desc: true });
    expect([{ name: "b" }, { name: "a", bytes: 1 }, { name: "c", bytes: 5 }].sort(cmp).map((x) => x.name)).toEqual(["c", "a", "b"]);
  });
});

describe("folder rows", () => {
  const listing = [
    { uri: "/lvmit", folder: true },
    { uri: "/eagle", folder: true },
    { uri: "/readme.txt", folder: false, size: 12, lastModified: "2026-12-01T00:00:00Z" },
    { uri: "/odd", folder: false, size: -1 },
  ];
  const rollup = node("docker-hosted", 10, 1000, {
    children: [
      node("lvmit", 8, 900, { modified: "2026-12-19T00:00:00Z" }),
      node("eagle", 1, 50),
      node("late", 1, 50),
    ],
  });

  it("merges the listing with the rollup's figures per sub-folder", () => {
    const rows = folderRows("", listing, rollup);
    const by = Object.fromEntries(rows.map((r) => [r.name, r]));
    expect(by.lvmit).toMatchObject({ path: "lvmit", folder: true, files: 8, bytes: 900, modified: "2026-12-19T00:00:00Z" });
    expect(by["readme.txt"]).toMatchObject({ folder: false, files: 1, bytes: 12, modified: "2026-12-01T00:00:00Z" });
    expect(by.odd.bytes).toBeUndefined();
    // A folder only the rollup knows is still listed.
    expect(by.late).toMatchObject({ folder: true, files: 1 });
    expect(folderRows("a/b", listing, null).find((r) => r.name === "lvmit")).toMatchObject({ path: "a/b/lvmit", bytes: undefined });
    expect(folderRows("", undefined, undefined)).toEqual([]);
  });

  it("sorts folders first, then by the chosen column with unknown values last", () => {
    const rows: Row[] = [
      { name: "b.jar", path: "b.jar", folder: false, bytes: 5, files: 1, modified: "2026-01-02T00:00:00Z" },
      { name: "a.jar", path: "a.jar", folder: false, bytes: 50, files: 1, modified: "2026-01-01T00:00:00Z" },
      { name: "x", path: "x", folder: true, bytes: 10, files: 3 },
      { name: "y", path: "y", folder: true, files: 1 },
      { name: "z", path: "z", folder: true, bytes: 30, files: 2 },
    ];
    const names = (key: "name" | "bytes" | "files" | "modified", desc: boolean) => sortRows(rows, { key, desc }).map((r) => r.name);
    expect(names("bytes", true)).toEqual(["z", "x", "y", "a.jar", "b.jar"]);
    expect(names("bytes", false)).toEqual(["x", "z", "y", "b.jar", "a.jar"]);
    expect(names("name", false)).toEqual(["x", "y", "z", "a.jar", "b.jar"]);
    expect(names("files", true)).toEqual(["x", "z", "y", "a.jar", "b.jar"]);
    expect(names("modified", true)).toEqual(["x", "y", "z", "b.jar", "a.jar"]);
    expect(defaultSort(rows)).toEqual({ key: "bytes", desc: true });
    expect(defaultSort([rows[0]])).toEqual({ key: "name", desc: false });
  });
});

describe("browser helpers", () => {
  it("computes a share of the folder", () => {
    expect(share(25, 100)).toBe(25);
    expect(share(undefined, 100)).toBe(0);
    expect(share(5, 0)).toBe(0);
    expect(share(200, 100)).toBe(100);
  });

  it("reads the search scope and the repositories it covers", () => {
    expect(parseScope(null)).toBe("folder");
    expect(parseScope("repo")).toBe("repo");
    expect(parseScope("all")).toBe("all");
    expect(parseScope("bogus")).toBe("folder");
    expect(scopeRepos("repo", "libs", ["libs", "npm"])).toEqual(["libs"]);
    expect(scopeRepos("all", "libs", ["libs", "npm"])).toEqual(["libs", "npm"]);
    expect(scopeRepos("all", "libs", undefined)).toBeUndefined();
  });

  it("builds breadcrumbs and joins paged rollup answers", () => {
    expect(crumbs("a/b/c")).toEqual([
      { label: "a", path: "a" },
      { label: "b", path: "a/b" },
      { label: "c", path: "a/b/c" },
    ]);
    expect(crumbs("")).toEqual([]);
    const merged = mergePages([
      node("lvmit", 3, 30, { children: [node("a", 1, 10)], more: 1 }),
      node("lvmit", 3, 30, { children: [node("b", 2, 20)] }),
    ]);
    expect(merged?.children?.map((c) => c.name)).toEqual(["a", "b"]);
    expect(merged?.more).toBeUndefined();
    expect(mergePages([null])).toBeNull();
    expect(mergePages([])).toBeNull();
  });
});
