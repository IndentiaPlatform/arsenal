import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  emptyProjectDraft,
  keyFromName,
  matchesProject,
  parseSize,
  projectBody,
  projectChanges,
  projectDraftOf,
  projectProblems,
  projectUsage,
  quotaOf,
  quotaStatus,
  repositoryUsages,
  withName,
} from "./model";

const fail = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });
const table = async (name = "Projects") => within(await screen.findByRole("region", { name })).findByRole("table");
const rowOf = async (name: string, list = "Projects") => (await within(await table(list)).findByRole("link", { name })).closest("tr") as HTMLElement;

/** Radix menus: focus and press Enter (they open on pointerdown, see UI-GAPS 2.5). */
async function chooseMenuItem(menu: string, item: string) {
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: menu });
  trigger.focus();
  await user.keyboard("{Enter}");
  await user.click(await screen.findByRole("menuitem", { name: item }));
  return user;
}

describe("project model", () => {
  it("reads sizes and the repositories of the storage summary", () => {
    expect(parseSize("3.4 MB")).toBe(Math.round(3.4 * 1024 ** 2));
    expect(parseSize("512 bytes")).toBe(512);
    expect(parseSize("1,5 GB")).toBe(1.5 * 1024 ** 3);
    expect(parseSize("7")).toBe(7);
    expect(parseSize("lots")).toBeUndefined();
    expect(parseSize("2 XB")).toBeUndefined();
    const usages = repositoryUsages({
      repositoriesSummaryList: [
        { repoKey: "b-local", repoType: "LOCAL", packageType: "Maven", usedSpace: "1 KB", filesCount: 2 },
        { repoKey: "a-remote", repoType: "REMOTE", usedSpaceInBytes: 10 },
        { repoKey: "TOTAL", repoType: "NA", usedSpace: "1 GB" },
        { repoKey: "auto-trashcan", usedSpace: "1 KB" },
        // A remote's cache counts for the remote, the repository a project holds.
        { repoKey: "npm-remote-cache", repoType: "CACHE", packageType: "npm", usedSpaceInBytes: 5, filesCount: 1 },
      ],
    });
    expect(usages).toEqual([
      { key: "a-remote", type: "remote", packageType: "", bytes: 10, files: 0 },
      { key: "b-local", type: "local", packageType: "maven", bytes: 1024, files: 2 },
      { key: "npm-remote", type: "remote", packageType: "npm", bytes: 5, files: 1 },
    ]);
    expect(repositoryUsages(undefined)).toEqual([]);
    const data = { repos: [{ ...usages[0], project: "p" }, { ...usages[1], project: "p" }, { ...usages[1], key: "c", project: "q" }], failed: [] };
    expect(projectUsage(data, "p")).toMatchObject({ bytes: 1034, files: 2 });
    expect(projectUsage(data, "p").repos.map((r) => r.key)).toEqual(["b-local", "a-remote"]);
    expect(projectUsage(undefined, "p")).toEqual({ repos: [], bytes: 0, files: 0 });
  });

  it("tells the quota status", () => {
    expect(quotaOf({ storage_quota_bytes: -1 })).toBeUndefined();
    expect(quotaOf({ storage_quota_bytes: 0 })).toBeUndefined();
    expect(quotaOf({ storage_quota_bytes: 5 })).toBe(5);
    expect(quotaStatus(10, undefined)).toEqual({ kind: "none", percent: 0 });
    expect(quotaStatus(50, 100)).toEqual({ kind: "ok", percent: 50 });
    expect(quotaStatus(80, 100)).toEqual({ kind: "near", percent: 80 });
    expect(quotaStatus(100, 100)).toEqual({ kind: "over", percent: 100 });
    expect(quotaStatus(150, 100).kind).toBe("over");
  });

  it("proposes a key from the name until it is typed and checks the draft", () => {
    expect(keyFromName("9 Mobile App!")).toBe("mobileapp");
    expect(keyFromName("x".repeat(40))).toHaveLength(32);
    const d = withName(emptyProjectDraft(), "Web Shop");
    expect(d.key).toBe("webshop");
    expect(withName({ ...d, key: "ws", keyEdited: true }, "Other").key).toBe("ws");
    expect(projectProblems(emptyProjectDraft(), true)).toEqual({ name: "required", key: "required" });
    expect(projectProblems({ ...d, key: "Web" }, true)).toEqual({ key: "invalid" });
    expect(projectProblems({ ...d, key: "a" }, true)).toEqual({ key: "invalid" });
    const existing = [{ project_key: "webshop", display_name: "Other" }, { project_key: "x1", display_name: "web shop" }];
    expect(projectProblems(d, true, existing)).toEqual({ name: "taken", key: "taken" });
    expect(projectProblems({ ...d, key: "" }, false)).toEqual({});
    expect(projectProblems({ ...d, quotaGb: "-1" }, true)).toEqual({ quota: "invalid" });
    expect(projectProblems({ ...d, quotaGb: "0" }, true)).toEqual({ quota: "invalid" });
    expect(projectProblems({ ...d, quotaGb: "2,5" }, true)).toEqual({});
    expect(projectProblems({ ...d, quotaGb: "2000000" }, true)).toEqual({ quota: "tooLarge" });
  });

  it("builds the create body and only the changed fields of an edit", () => {
    const d = { ...withName(emptyProjectDraft(), " Shop "), description: " d ", quotaGb: "1.5" };
    expect(projectBody(d)).toEqual({
      project_key: "shop",
      display_name: "Shop",
      description: "d",
      admin_privileges: { manage_members: true, manage_resources: true, index_resources: false },
      storage_quota_bytes: 1.5 * 1024 ** 3,
    });
    expect(projectBody({ ...d, quotaGb: "" }).storage_quota_bytes).toBe(-1);
    const before = projectDraftOf({ project_key: "p", display_name: "P", storage_quota_bytes: 2 * 1024 ** 3, admin_privileges: { manage_members: true } });
    expect(before).toMatchObject({ name: "P", key: "p", quotaGb: "2", privileges: { manage_members: true, manage_resources: false, index_resources: false } });
    expect(projectChanges(before, { ...before, name: "P ", quotaGb: "2.0" })).toEqual({});
    expect(projectChanges(before, { ...before, quotaGb: "", privileges: { ...before.privileges, index_resources: true } })).toEqual({
      storage_quota_bytes: -1,
      admin_privileges: { manage_members: true, manage_resources: false, index_resources: true },
    });
    expect(projectChanges(before, { ...before, description: "new" })).toEqual({ description: "new" });
    const small = projectDraftOf({ project_key: "s", storage_quota_bytes: 2 * 1024 ** 2 + 1 });
    expect(small.quotaGb).toBe("0.001953");
    expect(projectChanges(small, { ...small })).toEqual({});
    expect(matchesProject({ project_key: "alpha", description: "First" }, " FIR")).toBe(true);
    expect(matchesProject({ project_key: "alpha" }, "zz")).toBe(false);
  });
});

describe("projects page", () => {
  it("lists projects with repositories and quota status", async () => {
    renderApp("/admin/projects");
    expect(await screen.findByRole("heading", { level: 1, name: "Projects" })).toBeInTheDocument();
    const alpha = await rowOf("Alpha");
    expect(within(alpha).getByText("alpha")).toBeInTheDocument();
    await waitFor(() => expect(within(alpha).getByText("Over quota")).toBeInTheDocument());
    expect(within(alpha).getAllByRole("cell")[3]).toHaveTextContent("1");
    const beta = await rowOf("Beta");
    expect(within(beta).getByText("Near quota")).toBeInTheDocument();
    const gamma = await rowOf("Gamma");
    expect(within(gamma).getByText("No quota")).toBeInTheDocument();
    expect(within(gamma).getAllByRole("cell")[3]).toHaveTextContent("0");
    expect(screen.getByText("3 projects")).toBeInTheDocument();
  });

  it("searches in ?q= and clears a search without matches", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects");
    await rowOf("Alpha");
    await user.type(screen.getByLabelText("Search projects"), "first");
    await waitFor(() => expect(router.state.location.search).toBe("?q=first"));
    expect(screen.getByText("1 of 3 projects")).toBeInTheDocument();
    expect(within(await table()).queryByRole("link", { name: "Beta" })).not.toBeInTheDocument();
    await user.type(screen.getByLabelText("Search projects"), "zzz");
    expect(await screen.findByText("No matching projects")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(await rowOf("Beta")).toBeInTheDocument();
  });

  it("switches to the dashboard with cards", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects");
    await rowOf("Alpha");
    await user.click(screen.getByRole("radio", { name: "Dashboard" }));
    await waitFor(() => expect(router.state.location.search).toBe("?view=dashboard"));
    const cards = within(screen.getByRole("list", { name: "Projects" }));
    const alpha = cards.getByRole("group", { name: "Alpha" });
    expect(within(alpha).getByText("Manage members")).toBeInTheDocument();
    expect(await within(alpha).findByText("Over quota")).toBeInTheDocument();
    expect(within(alpha).getByRole("progressbar", { name: "Storage quota used" })).toBeInTheDocument();
    expect(within(cards.getByRole("group", { name: "Gamma" })).getByText("None")).toBeInTheDocument();
    await user.click(screen.getByRole("radio", { name: "List" }));
    await waitFor(() => expect(router.state.location.search).toBe(""));
  });

  it("creates a project after checking the fields", async () => {
    const user = userEvent.setup();
    renderApp("/admin/projects");
    await rowOf("Alpha");
    await user.click(screen.getByRole("button", { name: "Create new" }));
    const dialog = await screen.findByRole("dialog", { name: "Create a project" });
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(within(dialog).getByLabelText("Name")).toHaveAttribute("aria-invalid", "true");
    expect(within(dialog).getByText("Enter a project key.")).toBeInTheDocument();
    await user.type(within(dialog).getByLabelText("Name"), "Beta");
    expect(within(dialog).getByLabelText("Project key")).toHaveValue("beta");
    expect(within(dialog).getByText("Another project already has this name.")).toBeInTheDocument();
    expect(within(dialog).getByText("A project with this key already exists.")).toBeInTheDocument();
    await user.clear(within(dialog).getByLabelText("Name"));
    await user.type(within(dialog).getByLabelText("Name"), "Delta Shop");
    expect(within(dialog).getByLabelText("Project key")).toHaveValue("deltashop");
    await user.clear(within(dialog).getByLabelText("Project key"));
    await user.type(within(dialog).getByLabelText("Project key"), "delta");
    await user.type(within(dialog).getByLabelText("Storage quota (GB)"), "abc");
    expect(within(dialog).getByText("Enter a number of GB above 0, or leave the field empty.")).toBeInTheDocument();
    await user.clear(within(dialog).getByLabelText("Storage quota (GB)"));
    await user.type(within(dialog).getByLabelText("Storage quota (GB)"), "5");
    await user.click(within(dialog).getByRole("switch", { name: "Index resources" }));
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await screen.findByText("Created project Delta Shop.")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(state.projects.find((p) => p.project_key === "delta")).toMatchObject({
      display_name: "Delta Shop",
      storage_quota_bytes: 5 * 1024 ** 3,
      admin_privileges: { manage_members: true, manage_resources: true, index_resources: true },
    });
    expect(await rowOf("Delta Shop")).toBeInTheDocument();
  });

  it("shows a refused create in the dialog", async () => {
    server.use(http.post("*/access/api/v1/projects", () => fail(400, "Project limit reached")));
    const user = userEvent.setup();
    renderApp("/admin/projects");
    await rowOf("Alpha");
    await user.click(screen.getByRole("button", { name: "Create new" }));
    const dialog = await screen.findByRole("dialog", { name: "Create a project" });
    await user.type(within(dialog).getByLabelText("Name"), "Omega");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Project limit reached");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("deletes from the row menu and shows a refusal", async () => {
    renderApp("/admin/projects");
    await rowOf("Alpha");
    let user = await chooseMenuItem("Actions for Alpha", "Delete");
    let confirm = await screen.findByRole("alertdialog", { name: "Delete project Alpha?" });
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    expect(await within(confirm).findByRole("alert")).toHaveTextContent("Project 'alpha' still has repositories assigned");
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));

    user = await chooseMenuItem("Actions for Gamma", "Delete");
    confirm = await screen.findByRole("alertdialog", { name: "Delete project Gamma?" });
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Deleted project Gamma.")).toBeInTheDocument();
    await waitFor(() => expect(within(screen.getByRole("table")).queryByRole("link", { name: "Gamma" })).not.toBeInTheDocument());
    expect(state.projectCalls).toEqual(["delete:gamma"]);
  });

  it("edits settings from the row menu", async () => {
    renderApp("/admin/projects");
    await rowOf("Beta");
    const user = await chooseMenuItem("Actions for Beta", "Edit settings");
    const dialog = await screen.findByRole("dialog", { name: "Edit settings of Beta" });
    expect(within(dialog).queryByLabelText("Project key")).not.toBeInTheDocument();
    await user.clear(within(dialog).getByLabelText("Name"));
    await user.type(within(dialog).getByLabelText("Name"), "Beta Two");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved project Beta Two.")).toBeInTheDocument();
    expect(state.projectCalls).toEqual(["put:beta:display_name"]);
    expect(await rowOf("Beta Two")).toBeInTheDocument();
  });

  it("shows the empty state, list errors with retry and usage errors with retry", async () => {
    let broken = true;
    server.use(http.get("*/access/api/v1/projects", () => (broken ? fail(500, "Access is down") : HttpResponse.json([]))));
    const user = userEvent.setup();
    renderApp("/admin/projects");
    expect(await screen.findByRole("alert")).toHaveTextContent("Access is down");
    broken = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No projects yet")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Create new" })).toHaveLength(2);
  });

  it("says when storage use cannot be read and when single lookups fail", async () => {
    let broken = true;
    server.use(http.get("*/artifactory/api/storageinfo", () => (broken ? fail(500, "Storage summary unavailable") : undefined)));
    state.brokenRepoLookups = ["pypi-local"];
    const user = userEvent.setup();
    renderApp("/admin/projects");
    expect(await screen.findByText("Storage use and repository counts could not be read.")).toBeInTheDocument();
    const alpha = await rowOf("Alpha");
    expect(within(alpha).getByText(/^Quota .+, use unknown$/)).toBeInTheDocument();
    broken = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("note")).toHaveTextContent("The project of 1 repositories could not be read (pypi-local)");
    expect(within(await rowOf("Beta")).getAllByRole("cell")[3]).toHaveTextContent("0");
  });

  it("opens the scoped project when one is chosen in the header", async () => {
    const { router } = renderApp("/admin/projects?project=beta");
    expect(await screen.findByRole("heading", { level: 1, name: "Beta" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/admin/projects/beta");
  });

  it("is for admins only", async () => {
    state.isAdmin = false;
    renderApp("/admin/projects");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: "Create new" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/projects", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Projecten" })).toBeInTheDocument();
    expect(await within(await rowOf("Alpha", "Projecten")).findByText("Boven quotum")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Nieuw project" })).toBeInTheDocument();
  });
});

describe("project page", () => {
  it("shows the overview with details, quota and admin privileges", async () => {
    renderApp("/admin/projects/alpha");
    expect(await screen.findByRole("heading", { level: 1, name: "Alpha" })).toBeInTheDocument();
    expect(screen.getByText("Project key alpha")).toBeInTheDocument();
    expect(screen.getByText("First project")).toBeInTheDocument();
    expect(await screen.findByText("Over quota")).toBeInTheDocument();
    expect(screen.getAllByText("Allowed")).toHaveLength(2);
    expect(screen.getByText("Not allowed")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "All projects" })).toHaveAttribute("href", "/admin/projects");
  });

  it("edits settings with only the changed fields and says when nothing changed", async () => {
    const user = userEvent.setup();
    renderApp("/admin/projects/alpha");
    await user.click(await screen.findByRole("button", { name: "Edit settings" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit settings of Alpha" });
    expect(within(dialog).getByLabelText("Storage quota (GB)")).toHaveValue("2");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await within(dialog).findByText("Nothing changed.")).toBeInTheDocument();
    await user.clear(within(dialog).getByLabelText("Description"));
    await user.type(within(dialog).getByLabelText("Description"), "Renamed");
    await user.clear(within(dialog).getByLabelText("Storage quota (GB)"));
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved project Alpha.")).toBeInTheDocument();
    expect(state.projectCalls).toEqual(["put:alpha:description,storage_quota_bytes"]);
    expect(await screen.findByText("Renamed")).toBeInTheDocument();
    expect(await screen.findByText("No quota")).toBeInTheDocument();
  });

  it("shows a refused edit in the dialog", async () => {
    server.use(http.put("*/access/api/v1/projects/:key", () => fail(403, "Not allowed to change alpha")));
    const user = userEvent.setup();
    renderApp("/admin/projects/alpha");
    await user.click(await screen.findByRole("button", { name: "Edit settings" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit settings of Alpha" });
    await user.type(within(dialog).getByLabelText("Description"), "!");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Not allowed to change alpha");
  });

  it("lists the size per project repository on the Storage tab", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects/alpha");
    await screen.findByRole("heading", { level: 1, name: "Alpha" });
    screen.getByRole("tab", { name: "Storage" }).focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(router.state.location.search).toBe("?tab=storage"));
    const repos = await table("Project repositories");
    const row = within(repos).getByRole("link", { name: "libs-release-local" }).closest("tr") as HTMLElement;
    expect(within(row).getByText("maven")).toBeInTheDocument();
    expect(within(row).getByText("12")).toBeInTheDocument();
    expect(screen.getByText(/^1 repositories, .* in 12 files$/)).toBeInTheDocument();
  });

  it("says when a project has no repositories", async () => {
    renderApp("/admin/projects/gamma?tab=storage");
    expect(await screen.findByText("No repositories in this project")).toBeInTheDocument();
    expect(screen.getByText("No quota")).toBeInTheDocument();
  });

  it("deletes the project and returns to the list", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects/gamma");
    await user.click(await screen.findByRole("button", { name: "Delete" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Delete project Gamma?" });
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/projects"));
    expect(await screen.findByText("Deleted project Gamma.")).toBeInTheDocument();
  });

  it("says when the project does not exist and retries other errors", async () => {
    renderApp("/admin/projects/nope");
    expect(await screen.findByText("Project not found")).toBeInTheDocument();
    expect(screen.getByText("There is no project with the key nope.")).toBeInTheDocument();
  });

  it("retries a failed project read", async () => {
    let broken = true;
    server.use(http.get("*/access/api/v1/projects/:key", () => (broken ? fail(500, "Access is down") : undefined)));
    const user = userEvent.setup();
    renderApp("/admin/projects/beta");
    expect(await screen.findByRole("alert")).toHaveTextContent("Access is down");
    broken = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Beta" })).toBeInTheDocument();
  });

  it("follows another project chosen in the header scope", async () => {
    const { router } = renderApp("/admin/projects/alpha?project=beta");
    expect(await screen.findByRole("heading", { level: 1, name: "Beta" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/admin/projects/beta");
  });
});
