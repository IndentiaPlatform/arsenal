import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { mockRepos } from "../mocks/data";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  buildRows,
  configIndex,
  editUrl,
  inactiveReasons,
  multiSiteOf,
  readRecentRepos,
  RECENT_KEY,
  RECENT_MAX,
  recordRecentRepo,
  rowsForView,
} from "./model";
import { storageTreeRows, storageTreeTotals } from "./storageTree";

const list = async () => within(await screen.findByRole("region", { name: "Repositories" })).findByRole("table");
const keysShown = async () =>
  within(await list())
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[1].querySelector("a")?.textContent);
const rowOf = async (key: string) => (await screen.findByRole("link", { name: key })).closest("tr") as HTMLElement;

/** Radix menus and tabs: focus and press Enter (they open on pointerdown, see UI-GAPS 2.5). */
async function openRowMenu(key: string) {
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: `Actions for ${key}` });
  trigger.focus();
  await user.keyboard("{Enter}");
  return user;
}

describe("storage tree model", () => {
  const row = (key: string, packageType: string) => ({ key, packageType, rclass: "local" as const, inactive: [] });
  const node = (name: string, files: number, bytes: number, extra = {}) => ({ name, files, bytes, stored: bytes, ...extra });

  it("groups repositories by package type, largest first, with their folders", () => {
    const rows = storageTreeRows(
      [row("small", "maven"), row("big", "maven"), row("img", "docker"), row("new", "npm")],
      [
        node("small", 1, 10),
        node("big", 3, 500, { children: [node("org", 3, 500, { children: [node("a", 2, 400)], more: 4 })] }),
        node("img", 2, 300),
      ],
    );
    expect(rows.map((r) => [r.name, r.files, r.bytes])).toEqual([
      ["maven", 4, 510],
      ["docker", 2, 300],
      ["npm", undefined, undefined],
    ]);
    expect(rows[0].children?.map((r) => r.name)).toEqual(["big", "small"]);
    const org = rows[0].children?.[0].children?.[0];
    expect(org?.id).toBe("repo:big/org");
    expect(org?.children?.map((r) => [r.kind, r.name, r.more])).toEqual([
      ["folder", "a", undefined],
      ["more", "", 4],
    ]);
    // A repository the rollup does not know yet has no figures and no folders.
    expect(rows[2].children?.[0]).toEqual({ id: "repo:new", kind: "repo", name: "new" });
    expect(storageTreeTotals(rows)).toEqual({ repos: 3, files: 6, bytes: 810, stored: 810 });
  });
});

describe("repository list model", () => {
  it("derives multi-site and inactive state from the config document", () => {
    expect(multiSiteOf({ key: "f", rclass: "federated", packageType: "generic" })).toBe("federation");
    expect(multiSiteOf({ key: "f", rclass: "federated", packageType: "generic", replications: [{ url: "x" }] })).toBe("both");
    expect(multiSiteOf({ key: "l", rclass: "local", packageType: "maven", replications: [{ url: "x" }] })).toBe("replication");
    expect(multiSiteOf({ key: "l", rclass: "local", packageType: "maven", replications: [] })).toBeUndefined();
    expect(multiSiteOf(undefined)).toBeUndefined();

    expect(inactiveReasons({ key: "l", rclass: "local", packageType: "maven", blackedOut: true })).toEqual(["resolutionOff"]);
    expect(inactiveReasons({ key: "r", rclass: "remote", packageType: "npm", offline: true })).toEqual(["offline"]);
    // `offline` means nothing on a local repository.
    expect(inactiveReasons({ key: "l", rclass: "local", packageType: "npm", offline: true })).toEqual([]);
    expect(
      inactiveReasons({ key: "f", rclass: "federated", packageType: "generic", members: [{ url: "a" }, { url: "b", enabled: false }] }),
    ).toEqual(["syncPaused"]);
    expect(inactiveReasons(undefined)).toEqual([]);
  });

  it("joins the list with configs and last activity, and picks the rows of a view", () => {
    const configs = configIndex({ LOCAL: [mockRepos[0]], REMOTE: [mockRepos[1]] });
    const rows = buildRows(
      [
        { key: "libs-release-local", type: "LOCAL", packageType: "Maven" },
        { key: "npm-remote", type: "REMOTE", packageType: "Npm" },
        { key: "unknown", type: "VIRTUAL", packageType: "Go" },
      ],
      configs,
      [{ key: "npm-remote", rclass: "remote", packageType: "npm", lastActivity: "2026-01-01T00:00:00Z" }],
    );
    expect(rows.map((r) => [r.key, r.rclass, r.projectKey, r.multiSite, r.lastActivity, r.inactive])).toEqual([
      ["libs-release-local", "local", "alpha", "replication", undefined, []],
      ["npm-remote", "remote", undefined, "replication", "2026-01-01T00:00:00Z", ["offline"]],
      ["unknown", "virtual", undefined, undefined, undefined, []],
    ]);
    expect(rowsForView(rows, "inactive", []).map((r) => r.key)).toEqual(["npm-remote"]);
    expect(rowsForView(rows, "recent", ["gone", "unknown", "npm-remote"]).map((r) => r.key)).toEqual(["unknown", "npm-remote"]);
    expect(rowsForView(rows, "local", []).length).toBe(3);
    expect(editUrl({ key: "a b", rclass: "remote" }, "multi-site")).toBe("/admin/repositories/remote/a%20b/edit?tab=multi-site");
  });

  it("adds each repository's files and size from the storage summary, and leaves them unknown without one", () => {
    const list = [
      { key: "docker-hosted", type: "LOCAL", packageType: "Docker" },
      { key: "docker-group", type: "VIRTUAL", packageType: "Docker" },
    ];
    const usage = [{ key: "docker-hosted", type: "local", packageType: "docker", files: 56512, bytes: 12_701_965_806_581 }];
    expect(buildRows(list, new Map(), undefined, usage).map((r) => [r.key, r.files, r.bytes])).toEqual([
      ["docker-hosted", 56512, 12_701_965_806_581],
      ["docker-group", undefined, undefined],
    ]);
    expect(buildRows(list, new Map(), undefined).map((r) => [r.files, r.bytes])).toEqual([
      [undefined, undefined],
      [undefined, undefined],
    ]);
  });

  it("keeps the 20 most recently viewed repositories, newest first, without duplicates", () => {
    expect(readRecentRepos()).toEqual([]);
    for (let i = 0; i < 25; i++) recordRecentRepo(`r${i}`);
    recordRecentRepo("r10");
    const recent = readRecentRepos();
    expect(recent).toHaveLength(RECENT_MAX);
    expect(recent[0]).toBe("r10");
    expect(recent.filter((k) => k === "r10")).toHaveLength(1);
    localStorage.setItem(RECENT_KEY, "not json");
    expect(readRecentRepos()).toEqual([]);
  });
});

describe("/admin/repositories", () => {
  it("lists every repository with package type, last activity, project, multi-site and status", async () => {
    renderApp("/admin/repositories");
    expect(await screen.findByRole("heading", { name: "Repositories", level: 1 })).toBeInTheDocument();
    expect(await keysShown()).toHaveLength(mockRepos.length);
    const release = await rowOf("libs-release-local");
    expect(within(release).getByText("Maven")).toBeInTheDocument();
    expect(within(release).getByText("alpha")).toBeInTheDocument();
    expect(within(release).getByText("Replication")).toBeInTheDocument();
    expect(within(release).getByText(new Date("2026-11-20T09:30:00Z").toLocaleString("en"))).toBeInTheDocument();
    expect(within(await rowOf("libs-federated")).getByText("Both")).toBeInTheDocument();
    expect(within(await rowOf("libs-federated")).getByText("Sync paused")).toBeInTheDocument();
    expect(within(await rowOf("npm-remote")).getByText("Offline")).toBeInTheDocument();
    expect(within(await rowOf("cran-local")).getByText("Resolution off")).toBeInTheDocument();
    expect(within(await rowOf("helm-local")).getByText("Active")).toBeInTheDocument();
    expect(screen.getByText(`${mockRepos.length} repositories`)).toBeInTheDocument();
  });

  it("shows each repository's files and size from the storage summary, without holding the table for it", async () => {
    renderApp("/admin/repositories");
    const release = await rowOf("libs-release-local");
    expect(screen.getByRole("columnheader", { name: /Files/ })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: /Size/ })).toBeInTheDocument();
    await waitFor(() => expect(within(release).getByText("2,5 GB")).toBeInTheDocument());
    expect(within(release).getByText("12")).toBeInTheDocument();
    expect(screen.getByTitle(/counts once per image/)).toBeInTheDocument();
  });

  it("keeps the list when the storage rollup fails, with no files or size", async () => {
    server.use(http.get("*/artifactory/api/v1/storage/tree", () => HttpResponse.json({ errors: [{ status: 403, message: "Forbidden" }] }, { status: 403 })));
    renderApp("/admin/repositories");
    const release = await rowOf("libs-release-local");
    await waitFor(() => expect(within(release).getAllByText("—").length).toBeGreaterThanOrEqual(2));
    expect(within(release).queryByText("2,5 GB")).not.toBeInTheDocument();
    expect(await keysShown()).toHaveLength(mockRepos.length);
  });

  it("shows files and sizes as a tree by package type, repository and folder", async () => {
    const asked: string[] = [];
    server.events.on("request:start", ({ request }) => {
      if (request.url.includes("/api/v1/storage/tree")) asked.push(new URL(request.url).search);
    });
    const { router } = renderApp("/admin/repositories");
    await list();
    const user = userEvent.setup();
    await user.click(screen.getByRole("radio", { name: "Tree" }));
    await waitFor(() => expect(router.state.location.search).toContain("layout=tree"));
    const tree = await screen.findByRole("region", { name: "Storage per package type, repository and folder" });
    const release = (await within(tree).findByRole("link", { name: "libs-release-local" })).closest("tr") as HTMLElement;
    expect(within(release).getByText("12")).toBeInTheDocument();
    expect(within(release).getByText("2,5 GB")).toBeInTheDocument();
    expect(within(tree).getByText("Repositories")).toBeInTheDocument();
    expect(within(tree).getByText(/Counted at .*: 56 files in 1\.2 s\./)).toBeInTheDocument();
    // Folders open below their repository, with the ones the limit left out.
    expect(within(tree).queryByText("org")).not.toBeInTheDocument();
    await user.click(within(release).getByRole("button", { name: "Expand" }));
    const org = within(tree).getByText("org").closest("tr") as HTMLElement;
    await user.click(within(org).getByRole("button", { name: "Expand" }));
    expect(within(tree).getByText("acme")).toBeInTheDocument();
    expect(within(tree).getByText("… 2 more")).toBeInTheDocument();
    await user.click(within(tree).getByRole("button", { name: "Count again" }));
    expect(await within(tree).findByText(/in 2\.4 s\./)).toBeInTheDocument();
    expect(asked.some((q) => q.includes("refresh=true"))).toBe(true);
    // Back to the list.
    await user.click(screen.getByRole("radio", { name: "List" }));
    await waitFor(() => expect(router.state.location.search).not.toContain("layout"));
    expect(await list()).toBeInTheDocument();
  });

  it("shows one class per tab, kept in the URL", async () => {
    const { router } = renderApp("/admin/repositories");
    await list();
    const user = userEvent.setup();
    const remote = screen.getByRole("tab", { name: "Remote" });
    remote.focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(router.state.location.search).toContain("view=remote"));
    await waitFor(async () => expect(await keysShown()).toEqual(["npm-remote"]));
    expect(screen.queryByRole("columnheader", { name: /Class/ })).not.toBeInTheDocument();
  });

  it("filters by package type on the server and by key on the page, with a no-match state", async () => {
    const seen: string[] = [];
    server.events.on("request:start", ({ request }) => {
      const u = new URL(request.url);
      if (u.pathname.endsWith("/api/repositories")) seen.push(u.search);
    });
    renderApp("/admin/repositories?view=local&pkg=maven");
    await waitFor(async () => expect(await keysShown()).toEqual(["libs-release-local"]));
    expect(seen.some((s) => s.includes("type=local") && s.includes("packageType=maven"))).toBe(true);
    server.events.removeAllListeners();

    const user = userEvent.setup();
    await user.type(screen.getByPlaceholderText("Filter by key"), "nothing*");
    expect(await screen.findByText("No repository matches the filters")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    await waitFor(async () => expect((await keysShown()).length).toBeGreaterThan(1));
  });

  it("honours the header project scope", async () => {
    renderApp("/admin/repositories?project=beta");
    await waitFor(async () => expect(await keysShown()).toEqual(["pypi-local"]));
  });

  it("shows the inactive view: resolution off, offline remotes and paused federations", async () => {
    renderApp("/admin/repositories?view=inactive");
    await waitFor(async () => expect((await keysShown()).sort()).toEqual(["cran-local", "libs-federated", "npm-remote"]));
  });

  it("records repositories opened for editing and lists them under Recently viewed", async () => {
    const { router } = renderApp("/admin/repositories?view=recent");
    expect(await screen.findByText("No recently viewed repositories")).toBeInTheDocument();
    recordRecentRepo("helm-local");

    await router.navigate("/admin/repositories");
    const user = await openRowMenu("docker-local");
    await user.click(await screen.findByRole("menuitem", { name: "Edit" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/repositories/local/docker-local/edit"));
    expect(readRecentRepos()).toEqual(["docker-local", "helm-local"]);

    await router.navigate("/admin/repositories?view=recent");
    await waitFor(async () => expect(await keysShown()).toEqual(["docker-local", "helm-local"]));
  });

  it("offers Push configuration and Federation status for federated repositories only", async () => {
    renderApp("/admin/repositories");
    await list();
    let user = await openRowMenu("helm-local");
    expect(await screen.findByRole("menuitem", { name: "Edit" })).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "Push configuration" })).not.toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "Federation status" })).not.toBeInTheDocument();
    await user.keyboard("{Escape}");

    user = await openRowMenu("libs-federated");
    await user.click(await screen.findByRole("menuitem", { name: "Push configuration" }));
    expect(await screen.findByText("Configuration of libs-federated pushed to its members.")).toBeInTheDocument();
    expect(state.federationCalls).toEqual(["configSync:libs-federated"]);

    user = await openRowMenu("libs-federated");
    await user.click(await screen.findByRole("menuitem", { name: "Federation status" }));
    const dialog = await screen.findByRole("dialog", { name: "Federation status of libs-federated" });
    expect(await within(dialog).findByText("1,250")).toBeInTheDocument();
  });

  it("shows why Push configuration failed", async () => {
    server.use(http.post("*/artifactory/api/federation/configSync/:key", () => HttpResponse.json({ errors: [{ status: 409, message: "Members unreachable" }] }, { status: 409 })));
    renderApp("/admin/repositories");
    await list();
    const user = await openRowMenu("libs-federated");
    await user.click(await screen.findByRole("menuitem", { name: "Push configuration" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Members unreachable");
  });

  it("opens Set me up for a row", async () => {
    renderApp("/admin/repositories");
    await list();
    const user = await openRowMenu("pypi-local");
    await user.click(await screen.findByRole("menuitem", { name: "Set me up" }));
    const dialog = await screen.findByRole("dialog", { name: "Set me up" });
    expect(within(dialog).getByRole("combobox", { name: "Set up" })).toHaveValue("repo:pypi-local");
  });

  it("deletes one repository after confirmation", async () => {
    renderApp("/admin/repositories");
    await list();
    const user = await openRowMenu("helm-local");
    await user.click(await screen.findByRole("menuitem", { name: "Delete" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete repository helm-local?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(await screen.findByRole("status")).toHaveTextContent("Deleted helm-local.");
    await waitFor(() => expect(screen.queryByRole("link", { name: "helm-local" })).not.toBeInTheDocument());
    expect(state.repos.some((r) => r.key === "helm-local")).toBe(false);
  });

  it("keeps the dialog open with the server's error when a delete fails", async () => {
    server.use(http.delete("*/artifactory/api/repositories/:key", () => HttpResponse.json({ errors: [{ status: 409, message: "Repository is in use" }] }, { status: 409 })));
    renderApp("/admin/repositories");
    await list();
    const user = await openRowMenu("helm-local");
    await user.click(await screen.findByRole("menuitem", { name: "Delete" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Repository is in use");
  });

  it("deletes selected repositories in one batch and reports the ones that failed", async () => {
    let body: unknown;
    server.use(
      http.delete("*/artifactory/api/v2/repositories/batch", async ({ request }) => {
        body = await request.json();
        state.repos = state.repos.filter((r) => r.key !== "conda-local");
        return HttpResponse.json(
          {
            reports: [
              { repoKey: "chef-local", statusMsg: "Repository is in use", success: false },
              { repoKey: "conda-local", statusMsg: "Repository deleted", success: true },
            ],
          },
          { status: 207 },
        );
      }),
    );
    renderApp("/admin/repositories");
    await list();
    const user = userEvent.setup();
    await user.click(screen.getByRole("checkbox", { name: "Select conda-local" }));
    await user.click(screen.getByRole("checkbox", { name: "Select chef-local" }));
    await user.click(screen.getByRole("button", { name: "Delete selected (2)" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete 2 repositories?" });
    expect(within(within(dialog).getByRole("list", { name: "Repositories to delete" })).getAllByRole("listitem")).toHaveLength(2);
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("chef-local: Repository is in use");
    expect(body).toEqual(["chef-local", "conda-local"]);
    await user.click(within(dialog).getByRole("button", { name: "Close" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Deleted conda-local.");
    await waitFor(() => expect(screen.queryByRole("link", { name: "conda-local" })).not.toBeInTheDocument());
    expect(screen.getByRole("button", { name: "Delete selected (1)" })).toBeInTheDocument();
  });

  it("selects every row of the page from the header checkbox", async () => {
    renderApp("/admin/repositories");
    await list();
    const user = userEvent.setup();
    await user.click(screen.getByRole("checkbox", { name: "Select all repositories on this page" }));
    expect(screen.getByRole("button", { name: `Delete selected (${mockRepos.length})` })).toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: "Select all repositories on this page" }));
    expect(screen.queryByRole("button", { name: /Delete selected/ })).not.toBeInTheDocument();
  });

  it("pages long lists", async () => {
    state.repos = Array.from({ length: 30 }, (_, i) => ({ key: `repo-${String(i).padStart(2, "0")}`, rclass: "local" as const, packageType: "generic" }));
    const { router } = renderApp("/admin/repositories");
    await waitFor(async () => expect(await keysShown()).toHaveLength(25));
    const pages = screen.getByRole("navigation", { name: "Pages" });
    await userEvent.setup().click(within(pages).getByRole("link", { name: "Page 2" }));
    await waitFor(async () => expect(await keysShown()).toHaveLength(5));
    expect(router.state.location.search).toContain("page=2");
    expect(within(pages).getByRole("link", { name: "Next" })).toHaveAttribute("aria-disabled", "true");
  });

  it("shows the empty state when there are no repositories", async () => {
    state.repos = [];
    renderApp("/admin/repositories");
    expect(await screen.findByText("No repositories yet")).toBeInTheDocument();
  });

  it("shows an error with retry when the configurations cannot be read", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/repositories/configurations", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Config store down" }] }, { status: 500 }) : undefined,
      ),
    );
    renderApp("/admin/repositories");
    expect(await screen.findByRole("alert")).toHaveTextContent("Config store down");
    fail = false;
    await userEvent.setup().click(screen.getByRole("button", { name: "Retry" }));
    expect(await list()).toBeInTheDocument();
  });

  it("still lists repositories when the last activity is unavailable", async () => {
    server.use(http.get("*/artifactory/api/v3/repositories", () => HttpResponse.json({ errors: [{ status: 404, message: "Not found" }] }, { status: 404 })));
    renderApp("/admin/repositories");
    expect(await keysShown()).toHaveLength(mockRepos.length);
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/repositories");
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("shows Dutch labels", async () => {
    renderApp("/admin/repositories", "nl");
    expect(await screen.findByRole("tab", { name: "Recent bekeken" })).toBeInTheDocument();
    expect(await screen.findByRole("columnheader", { name: /Laatste activiteit/ })).toBeInTheDocument();
  });
});
