/**
 * Quick repository creation (task 3.4): for each chosen package type a
 * local, a remote and a virtual repository named `<prefix>-<type>-<class>`,
 * the virtual including the other two and deploying to the local.
 */
import type { RepositoryConfig } from "../api/types";
import { createBody, isHttpUrl, keyProblem, newConfig, PACKAGE_TYPES } from "./editorModel";

export const PREFIX_MAX = 20;

/** Usual public upstream of each package type; types without one need a URL typed in. */
export const DEFAULT_UPSTREAM: Record<string, string> = {
  maven: "https://repo1.maven.org/maven2/",
  gradle: "https://repo1.maven.org/maven2/",
  npm: "https://registry.npmjs.org",
  pypi: "https://files.pythonhosted.org",
  docker: "https://registry-1.docker.io/",
  go: "https://proxy.golang.org",
  cargo: "https://index.crates.io/",
  nuget: "https://www.nuget.org/",
  terraform: "https://registry.terraform.io",
  debian: "http://deb.debian.org/debian",
  conda: "https://repo.anaconda.com/pkgs/main",
  cran: "https://cran.r-project.org/",
  gems: "https://rubygems.org/",
  conan: "https://center2.conan.io",
  ansible: "https://galaxy.ansible.com",
  chef: "https://supermarket.chef.io",
};

/** Package types offered, in the order of the create wizard. */
export const QUICK_TYPES = PACKAGE_TYPES.map((p) => p.id);

export type PrefixProblem = "required" | "length" | "chars";

/** A prefix of at most 20 letters, digits, `.`, `_` or `-`. */
export function prefixProblem(prefix: string): PrefixProblem | undefined {
  const p = prefix.trim();
  if (!p) return "required";
  if (p.length > PREFIX_MAX) return "length";
  // The same characters as a key (REQ-REPOS-007).
  return keyProblem(p, "local") ? "chars" : undefined;
}

export type QuickClass = "local" | "remote" | "virtual";
export const QUICK_CLASSES: QuickClass[] = ["local", "remote", "virtual"];

export type PlannedRepo = { key: string; rclass: QuickClass; packageType: string };

export const quickKey = (prefix: string, type: string, rclass: QuickClass) => `${prefix.trim()}-${type}-${rclass}`;

/** The repositories to create, type by type: local, remote, then the virtual over both. */
export function plannedRepos(prefix: string, types: string[]): PlannedRepo[] {
  return types.flatMap((type) => QUICK_CLASSES.map((rclass) => ({ key: quickKey(prefix, type, rclass), rclass, packageType: type })));
}

/** The upstream URL of each type that is missing or not an absolute http(s) URL. */
export function urlProblems(types: string[], urls: Record<string, string>): Record<string, "required" | "url"> {
  const out: Record<string, "required" | "url"> = {};
  for (const t of types) {
    const u = (urls[t] ?? "").trim();
    if (!u) out[t] = "required";
    else if (!isHttpUrl(u)) out[t] = "url";
  }
  return out;
}

/** Create body of one planned repository; a virtual gets the members that were created. */
export function quickConfig(repo: PlannedRepo, url: string, members: { local?: string; remote?: string }): RepositoryConfig {
  const c: RepositoryConfig = { ...newConfig(repo.rclass, repo.packageType), key: repo.key };
  if (repo.rclass === "remote") c.url = url.trim();
  if (repo.rclass === "virtual") {
    c.repositories = [members.local, members.remote].filter((k): k is string => Boolean(k));
    c.defaultDeploymentRepo = members.local ?? "";
  }
  return createBody(c);
}

export type QuickStatus = "queued" | "running" | "done" | "error" | "skipped";
export type QuickResult = PlannedRepo & { status: QuickStatus; message?: string };

/**
 * Create the planned repositories one after the other, reporting each change
 * through `onChange`. A failed create does not stop the others; a virtual
 * whose local and remote both failed is skipped.
 */
export async function runQuick(
  planned: PlannedRepo[],
  urls: Record<string, string>,
  create: (config: RepositoryConfig) => Promise<unknown>,
  onChange: (results: QuickResult[]) => void,
): Promise<QuickResult[]> {
  let results: QuickResult[] = planned.map((p) => ({ ...p, status: "queued" }));
  const update = (i: number, patch: Partial<QuickResult>) => {
    results = results.map((r, j) => (j === i ? { ...r, ...patch } : r));
    onChange(results);
  };
  onChange(results);
  for (let i = 0; i < planned.length; i++) {
    const repo = planned[i];
    const created = (rclass: QuickClass) =>
      results.find((r) => r.packageType === repo.packageType && r.rclass === rclass && r.status === "done")?.key;
    const members = { local: created("local"), remote: created("remote") };
    if (repo.rclass === "virtual" && !members.local && !members.remote) {
      update(i, { status: "skipped" });
      continue;
    }
    update(i, { status: "running" });
    try {
      await create(quickConfig(repo, urls[repo.packageType] ?? "", members));
      update(i, { status: "done" });
    } catch (e) {
      update(i, { status: "error", message: e instanceof Error ? e.message : String(e) });
    }
  }
  return results;
}
