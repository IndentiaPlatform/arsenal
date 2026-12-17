import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  addMembersProblems,
  addMembersRequests,
  matchesMember,
  memberRows,
  roleScope,
  sameRoles,
  sortRolesForPicking,
  toggleRole,
} from "./members";

const fail = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });
const table = async (name: string) => within(await screen.findByRole("region", { name })).findByRole("table");
const namesIn = async (name: string) =>
  within(await table(name))
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0].textContent);

/** Radix menus: focus and press Enter (they open on pointerdown, see UI-GAPS 2.5). */
async function chooseMenuItem(menu: string, item: string) {
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: menu });
  trigger.focus();
  await user.keyboard("{Enter}");
  await user.click(await screen.findByRole("menuitem", { name: item }));
  return user;
}

describe("project member model", () => {
  const rows = memberRows(
    [
      { name: "dev", roles: ["Developer"] },
      { name: "ops", roles: ["Viewer"] },
    ],
    [{ name: "ops", roles: ["Developer"] }, { name: "readers" }],
  );

  it("lists users and groups by name, users first on a tie", () => {
    expect(rows.map((r) => `${r.kind}:${r.name}`)).toEqual(["users:dev", "users:ops", "groups:ops", "groups:readers"]);
    expect(rows[3].roles).toEqual([]);
  });

  it("filters by kind and a partial name or role", () => {
    const names = (kind: "all" | "users" | "groups", query: string) => rows.filter((r) => matchesMember(r, { kind, query })).map((r) => `${r.kind}:${r.name}`);
    expect(names("groups", "")).toEqual(["groups:ops", "groups:readers"]);
    expect(names("all", "VIEW")).toEqual(["users:ops"]);
    expect(names("users", "develop")).toEqual(["users:dev"]);
  });

  it("checks the add form and merges roles of existing members", () => {
    expect(addMembersProblems({ users: [], groups: [], roles: [] })).toEqual({ members: "required", roles: "required" });
    expect(addMembersProblems({ users: [], groups: ["ops"], roles: ["Viewer"] })).toEqual({});
    expect(addMembersRequests({ users: ["dev", "new"], groups: ["ops"], roles: ["Viewer", "Developer"] }, rows)).toEqual([
      { kind: "users", name: "dev", roles: ["Developer", "Viewer"], existing: true },
      { kind: "users", name: "new", roles: ["Viewer", "Developer"], existing: false },
      { kind: "groups", name: "ops", roles: ["Developer", "Viewer"], existing: true },
    ]);
  });

  it("ticks roles and compares them without order", () => {
    expect(toggleRole(["A"], "B", true)).toEqual(["A", "B"]);
    expect(toggleRole(["A", "B"], "A", false)).toEqual(["B"]);
    expect(toggleRole(["A"], "A", true)).toEqual(["A"]);
    expect(sameRoles(["A", "B"], ["B", "A"])).toBe(true);
    expect(sameRoles(["A"], ["A", "B"])).toBe(false);
  });

  it("tells project roles from global ones and lists project roles first", () => {
    expect(roleScope("CUSTOM")).toBe("project");
    expect(roleScope("custom")).toBe("project");
    for (const type of ["CUSTOM_GLOBAL", "PREDEFINED", "ADMIN", undefined]) expect(roleScope(type)).toBe("global");
    expect(
      sortRolesForPicking([
        { name: "Viewer", type: "PREDEFINED" },
        { name: "Zeta", type: "CUSTOM" },
        { name: "Alpha", type: "CUSTOM" },
        { name: "Admin", type: "ADMIN" },
      ]).map((r) => r.name),
    ).toEqual(["Alpha", "Zeta", "Admin", "Viewer"]);
  });
});

describe("project members page", () => {
  it("lists users and groups with their roles", async () => {
    renderApp("/admin/projects/alpha/members");
    expect(await screen.findByRole("heading", { level: 1, name: "Alpha" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Members", selected: true })).toBeInTheDocument();
    expect(await namesIn("Project members")).toEqual(["admin", "dev", "readers"]);
    const row = within(await table("Project members")).getByText("dev").closest("tr") as HTMLElement;
    expect(within(row).getByText("User")).toBeInTheDocument();
    expect(within(row).getByText("Developer")).toBeInTheDocument();
    expect(within(row).getByText("QA tester")).toBeInTheDocument();
    expect(screen.getByText("3 members")).toBeInTheDocument();
  });

  it("searches by name or role in ?q= and filters by kind", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects/alpha/members?q=qa");
    expect(await namesIn("Project members")).toEqual(["dev"]);
    expect(screen.getByText("1 of 3 members")).toBeInTheDocument();
    await user.clear(screen.getByRole("textbox", { name: "Search members" }));
    await user.selectOptions(screen.getByRole("combobox", { name: "Show" }), "groups");
    expect(await namesIn("Project members")).toEqual(["readers"]);
    expect(router.state.location.search).toBe("");
    await user.type(screen.getByRole("textbox", { name: "Search members" }), "nobody");
    expect(await screen.findByText("No matching members")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(await namesIn("Project members")).toEqual(["admin", "dev", "readers"]);
  });

  it("adds users and groups with roles after checking the form", async () => {
    const user = userEvent.setup();
    renderApp("/admin/projects/alpha/members");
    await table("Project members");
    await user.click(screen.getByRole("button", { name: "Add members" }));
    const dialog = await screen.findByRole("dialog", { name: "Add members" });
    await user.click(within(dialog).getByRole("button", { name: "Add to project" }));
    expect(within(dialog).getByText("Pick at least one user or group.")).toBeInTheDocument();
    expect(within(dialog).getByText("Tick at least one role.")).toBeInTheDocument();

    await user.type(within(dialog).getByRole("textbox", { name: "Users" }), "olga{Enter}");
    await user.type(within(dialog).getByRole("textbox", { name: "Users" }), "dev{Enter}");
    await user.type(within(dialog).getByRole("textbox", { name: "Groups" }), "developers{Enter}");
    const roles = within(dialog).getByRole("group", { name: "Roles" });
    // Project roles come first.
    expect(within(roles).getAllByRole("checkbox")[0]).toHaveAccessibleName(/^QA tester/);
    await user.click(within(roles).getByRole("checkbox", { name: /^Viewer/ }));
    await user.click(within(dialog).getByRole("button", { name: "Add to project" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("Members added: 3.")).toBeInTheDocument();
    expect(state.projectMemberCalls).toEqual([
      "put-users:alpha:olga:Viewer",
      "put-users:alpha:dev:Developer,QA tester,Viewer",
      "put-groups:alpha:developers:Viewer",
    ]);
    expect(await namesIn("Project members")).toEqual(["admin", "dev", "developers", "olga", "readers"]);
  });

  it("reports the members that could not be added and keeps only those", async () => {
    const user = userEvent.setup();
    renderApp("/admin/projects/alpha/members");
    await table("Project members");
    await user.click(screen.getByRole("button", { name: "Add members" }));
    const dialog = await screen.findByRole("dialog", { name: "Add members" });
    await user.type(within(dialog).getByRole("textbox", { name: "Users" }), "nobody{Enter}");
    await user.type(within(dialog).getByRole("textbox", { name: "Users" }), "olga{Enter}");
    await user.click(await within(dialog).findByRole("checkbox", { name: /^QA tester/ }));
    await user.click(within(dialog).getByRole("button", { name: "Add to project" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("nobody: User 'nobody' not found");
    expect(screen.getByText("Members added: 1.")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Remove user nobody" })).toBeInTheDocument();
    expect(within(dialog).queryByRole("button", { name: "Remove user olga" })).not.toBeInTheDocument();
  });

  it("edits a member's roles with a PUT only when they changed", async () => {
    const user = userEvent.setup();
    renderApp("/admin/projects/alpha/members");
    await table("Project members");
    await chooseMenuItem("Actions for dev", "Edit roles");
    const dialog = await screen.findByRole("dialog", { name: "Roles of dev" });
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(within(dialog).getByText("Nothing changed.")).toBeInTheDocument();
    await user.click(await within(dialog).findByRole("checkbox", { name: /^Developer/ }));
    await user.click(within(dialog).getByRole("checkbox", { name: /^QA tester/ }));
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(within(dialog).getByText("Tick at least one role.")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("checkbox", { name: /^Viewer/ }));
    server.use(http.put("*/access/api/v1/projects/:key/users/:name", () => fail(403, "Not allowed in alpha")));
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Not allowed in alpha");
    server.resetHandlers();
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("Roles of dev saved.")).toBeInTheDocument();
    expect(state.projectMemberCalls).toEqual(["put-users:alpha:dev:Viewer"]);
  });

  it("removes a member after confirmation and shows a refusal", async () => {
    renderApp("/admin/projects/alpha/members");
    await table("Project members");
    server.use(http.delete("*/access/api/v1/projects/:key/groups/:name", () => fail(409, "readers is locked"), { once: true }));
    const user = await chooseMenuItem("Actions for readers", "Remove");
    const dialog = await screen.findByRole("alertdialog", { name: "Remove readers from the project?" });
    expect(dialog).toHaveTextContent("The group loses every role in alpha.");
    await user.click(within(dialog).getByRole("button", { name: "Remove" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("readers is locked");
    await user.click(within(dialog).getByRole("button", { name: "Remove" }));
    expect(await screen.findByText("readers was removed from the project.")).toBeInTheDocument();
    expect(state.projectMemberCalls).toEqual(["delete-groups:alpha:readers"]);
    await waitFor(async () => expect(await namesIn("Project members")).toEqual(["admin", "dev"]));
  });

  it("shows an empty state with Add members", async () => {
    renderApp("/admin/projects/gamma/members");
    expect(await screen.findByText("No members yet")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Add members" })).toHaveLength(2);
  });

  it("shows loading, then an error with retry", async () => {
    const user = userEvent.setup();
    state.brokenProjectLists = ["alpha"];
    renderApp("/admin/projects/alpha/members");
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not read the");
    state.brokenProjectLists = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await namesIn("Project members")).toEqual(["admin", "dev", "readers"]);
  });

  it("opens Members and Roles from the project tabs and keeps the scope", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/projects/alpha?project=alpha");
    await screen.findByRole("heading", { level: 1, name: "Alpha" });
    screen.getByRole("tab", { name: "Members" }).focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/projects/alpha/members"));
    expect(router.state.location.search).toBe("?project=alpha");
    expect(await table("Project members")).toBeInTheDocument();
    screen.getByRole("tab", { name: "Roles" }).focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/projects/alpha/roles"));
    expect(await table("Project roles")).toBeInTheDocument();
  });

  it("follows another project chosen in the header on the same tab", async () => {
    const { router } = renderApp("/admin/projects/alpha/roles?project=beta");
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/projects/beta/roles"));
    expect(await screen.findByRole("heading", { level: 1, name: "Beta" })).toBeInTheDocument();
  });

  it("is hidden from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/admin/projects/alpha/members");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: "Add members" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/projects/alpha/members", "nl");
    expect(await screen.findByRole("tab", { name: "Leden", selected: true })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Leden toevoegen" })).toBeInTheDocument();
    const row = within(await table("Projectleden")).getByText("readers").closest("tr") as HTMLElement;
    expect(within(row).getByText("Groep")).toBeInTheDocument();
  });
});

describe("project roles page", () => {
  it("splits project roles from the read-only global roles", async () => {
    const user = userEvent.setup();
    renderApp("/admin/projects/alpha/roles");
    expect(await namesIn("Project roles")).toEqual(["QA tester"]);
    expect(screen.getByRole("tab", { name: /Project roles/, selected: true })).toHaveTextContent("1");
    screen.getByRole("tab", { name: /Global roles/ }).focus();
    await user.keyboard("{Enter}");
    expect(await namesIn("Global roles")).toEqual(["Developer", "Viewer", "Release manager", "Project Admin"]);
    const row = within(await table("Global roles")).getByText("Project Admin").closest("tr") as HTMLElement;
    expect(within(row).getByText("Project admin")).toBeInTheDocument();
    await chooseMenuItem("Actions for Release manager", "View");
    expect(screen.queryByRole("menuitem", { name: "Delete" })).not.toBeInTheDocument();
    const sheet = await screen.findByRole("dialog", { name: "Role Release manager" });
    expect(within(sheet).getByRole("checkbox", { name: "Create on Release bundles" })).toBeDisabled();
  });

  it("creates a project role as a CUSTOM role of the project", async () => {
    const user = userEvent.setup();
    renderApp("/admin/projects/alpha/roles");
    await table("Project roles");
    await user.click(screen.getByRole("button", { name: "Create project role" }));
    const sheet = await screen.findByRole("dialog", { name: "New project role" });
    await user.type(within(sheet).getByRole("textbox", { name: "Name" }), "viewer");
    await user.click(within(sheet).getByRole("button", { name: "Create role" }));
    expect(within(sheet).getByText("A role with this name already exists.")).toBeInTheDocument();
    await user.clear(within(sheet).getByRole("textbox", { name: "Name" }));
    await user.type(within(sheet).getByRole("textbox", { name: "Name" }), "Deployer");
    await user.type(within(sheet).getByRole("textbox", { name: "Environments" }), "DEV{Enter}");
    await user.click(within(sheet).getByRole("checkbox", { name: "Deploy on Repositories" }));
    await user.click(within(sheet).getByRole("button", { name: "Create role" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("Role Deployer was created.")).toBeInTheDocument();
    expect(state.projectMemberCalls).toEqual(["post-role:alpha:Deployer:CUSTOM"]);
    expect(await namesIn("Project roles")).toEqual(["QA tester", "Deployer"]);
    expect(state.roles.some((r) => r.name === "Deployer")).toBe(false);
  });

  it("edits a project role", async () => {
    const user = userEvent.setup();
    renderApp("/admin/projects/alpha/roles");
    await user.click(await screen.findByRole("button", { name: "QA tester" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit role QA tester" });
    await user.click(await within(sheet).findByRole("checkbox", { name: "Read on Release bundles" }));
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(state.projectMemberCalls).toEqual(["put-role:alpha:QA tester"]);
    expect(state.projectRoles.alpha[0].actions).toContain("READ_RELEASE_BUNDLE");
  });

  it("deletes a project role and shows a refusal for one in use", async () => {
    state.projectRoles.alpha.push({ name: "Spare", type: "CUSTOM", environments: ["DEV"], actions: ["READ_BUILD"] });
    renderApp("/admin/projects/alpha/roles");
    await table("Project roles");
    let user = await chooseMenuItem("Actions for QA tester", "Delete");
    let dialog = await screen.findByRole("alertdialog", { name: "Delete role QA tester?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("still assigned to members");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    user = await chooseMenuItem("Actions for Spare", "Delete");
    dialog = await screen.findByRole("alertdialog", { name: "Delete role Spare?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Role Spare was deleted.")).toBeInTheDocument();
    expect(state.projectMemberCalls).toEqual(["delete-role:alpha:Spare"]);
    await waitFor(async () => expect(await namesIn("Project roles")).toEqual(["QA tester"]));
  });

  it("shows an empty project tab with Create project role", async () => {
    renderApp("/admin/projects/beta/roles");
    expect(await screen.findByText("No project roles yet")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Create project role" })).toHaveLength(2);
  });

  it("shows an error with retry", async () => {
    const user = userEvent.setup();
    state.brokenProjectLists = ["alpha"];
    renderApp("/admin/projects/alpha/roles");
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not read the roles of 'alpha'");
    state.brokenProjectLists = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await namesIn("Project roles")).toEqual(["QA tester"]);
  });
});
