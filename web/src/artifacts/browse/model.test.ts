import { describe, expect, it } from "vitest";
import type { RepositorySummary, StorageTreeNode } from "../../api/types";
import {
  crumbs,
  defaultSort,
  EMPTY_GROUP,
  folderRows,
  groupRepos,
  isEmptyRepo,
  mergePages,
  parseScope,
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
