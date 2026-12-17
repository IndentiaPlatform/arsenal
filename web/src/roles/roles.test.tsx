import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  buildRoleRow,
  emptyRoleDraft,
  environmentsOf,
  matchesRole,
  roleBody,
  roleChanged,
  roleDraftOf,
  roleKind,
  roleProblems,
  toggleRoleAction,
} from "./model";

const table = async () => within(await screen.findByRole("region", { name: "Roles" })).findByRole("table");
const namesShown = async () =>
  within(await table())
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0].textContent);
const rowOf = async (name: string) => (await within(await table()).findByRole("button", { name })).closest("tr") as HTMLElement;
const fail = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });

/** Radix menus: focus and press Enter (they open on pointerdown, see UI-GAPS 2.5). */
async function chooseMenuItem(menu: string, item: string) {
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: menu });
  trigger.focus();
  await user.keyboard("{Enter}");
  await user.click(await screen.findByRole("menuitem", { name: item }));
  return user;
}

describe("role model", () => {
  it("builds rows with grants per resource, kind and unknown actions", () => {
    const row = buildRoleRow({ name: "r", type: "CUSTOM_GLOBAL", environments: ["DEV"], actions: ["deploy_build", "READ_BUILD", "TRIGGER_PIPELINE"] });
    expect(row).toMatchObject({ kind: "custom", grants: [{ resource: "build", verbs: ["read", "deploy"] }], other: ["TRIGGER_PIPELINE"], actionCount: 3 });
    expect(buildRoleRow({ name: "x" })).toMatchObject({ description: "", type: "", kind: "predefined", environments: [], grants: [], actionCount: 0 });
    expect(roleKind("ADMIN")).toBe("predefined");
    expect(roleKind("custom")).toBe("custom");
    expect(environmentsOf([{ environments: ["PROD", "DEV"] }, { environments: ["DEV"] }])).toEqual(["DEV", "PROD"]);
  });

  it("filters on kind, environment and name, description or action", () => {
    const row = buildRoleRow({ name: "Ops", description: "Runs things", type: "CUSTOM", environments: ["PROD"], actions: ["READ_REPOSITORY"] });
    const all = { kind: "all", environment: "", query: "" } as const;
    expect(matchesRole(row, all)).toBe(true);
    expect(matchesRole(row, { ...all, kind: "predefined" })).toBe(false);
    expect(matchesRole(row, { ...all, environment: "DEV" })).toBe(false);
    expect(matchesRole(row, { ...all, query: " runs" })).toBe(true);
    expect(matchesRole(row, { ...all, query: "read_repo" })).toBe(true);
    expect(matchesRole(row, { ...all, query: "zz" })).toBe(false);
  });

  it("ticks Read with any action and clears a resource with Read", () => {
    expect(toggleRoleAction([], "repository", "delete", true).sort()).toEqual(["DELETE_OVERWRITE_REPOSITORY", "READ_REPOSITORY"]);
    expect(toggleRoleAction(["READ_REPOSITORY", "DEPLOY_CACHE_REPOSITORY", "READ_BUILD"], "repository", "read", false)).toEqual(["READ_BUILD"]);
    expect(toggleRoleAction(["READ_BUILD", "DEPLOY_BUILD"], "build", "deploy", false)).toEqual(["READ_BUILD"]);
    expect(toggleRoleAction(["X"], "repository", "distribute", true)).toEqual(["X"]);
  });

  it("checks drafts, builds bodies and spots changes", () => {
    expect(roleProblems(emptyRoleDraft(), true)).toEqual({ name: "required", environments: "required", actions: "required" });
    const d = { name: "a:b", description: "", environments: ["DEV"], actions: ["READ_BUILD"] };
    expect(roleProblems(d, true)).toEqual({ name: "invalid" });
    expect(roleProblems({ ...d, name: "viewer" }, true, ["Viewer"])).toEqual({ name: "taken" });
    expect(roleProblems({ ...d, name: "" }, false)).toEqual({});
    expect(roleBody({ ...d, name: " n ", description: " x " })).toEqual({ name: "n", description: "x", type: "CUSTOM_GLOBAL", environments: ["DEV"], actions: ["READ_BUILD"] });
    expect(roleBody(d, "CUSTOM").type).toBe("CUSTOM");
    const before = roleDraftOf({ name: "r", environments: ["DEV", "PROD"], actions: ["read_build"] });
    expect(before.actions).toEqual(["READ_BUILD"]);
    expect(roleChanged(before, { ...before, environments: ["PROD", "DEV"] })).toBe(false);
    expect(roleChanged(before, { ...before, description: " " })).toBe(false);
    expect(roleChanged(before, { ...before, actions: [] })).toBe(true);
  });
});

describe("/admin/roles", () => {
  it("lists roles with type, environments and actions, by tab, environment and search", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/roles");
    expect(await screen.findByRole("heading", { level: 1, name: "Roles" })).toBeInTheDocument();
    expect(await namesShown()).toEqual(["Developer", "Viewer", "Release manager"]);
    const dev = await rowOf("Developer");
    expect(within(dev).getByText("Predefined")).toBeInTheDocument();
    expect(within(dev).getByText("Repositories:")).toBeInTheDocument();
    expect(within(dev).getByText("Annotate")).toBeInTheDocument();
    const rm = await rowOf("Release manager");
    expect(within(rm).getByText("Custom")).toBeInTheDocument();
    expect(within(rm).getByText("Distribute")).toBeInTheDocument();
    expect(within(rm).getByText("TRIGGER_PIPELINE")).toBeInTheDocument();
    expect(screen.getByText("3 roles")).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: /Custom/ }));
    expect(await namesShown()).toEqual(["Release manager"]);
    await user.click(screen.getByRole("tab", { name: /Predefined/ }));
    expect(await namesShown()).toEqual(["Developer", "Viewer"]);
    await user.selectOptions(screen.getByRole("combobox", { name: "Environment" }), "PROD");
    expect(await namesShown()).toEqual(["Viewer"]);
    await user.click(screen.getByRole("tab", { name: /All/ }));
    expect(await namesShown()).toEqual(["Viewer", "Release manager"]);

    await user.type(screen.getByRole("textbox", { name: "Search roles" }), "promotes");
    expect(await namesShown()).toEqual(["Release manager"]);
    expect(router.state.location.search).toBe("?q=promotes");
    expect(screen.getByText("1 of 3 roles")).toBeInTheDocument();
    await user.type(screen.getByRole("textbox", { name: "Search roles" }), "zz");
    expect(await screen.findByText("No matching roles")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(await namesShown()).toHaveLength(3);
    expect(screen.getByRole("combobox", { name: "Environment" })).toHaveValue("");

    await user.click(within(await table()).getByRole("button", { name: "Sort name" }));
    expect(await namesShown()).toEqual(["Developer", "Release manager", "Viewer"]);
  });

  it("creates a role after checking the form", async () => {
    const user = userEvent.setup();
    renderApp("/admin/roles");
    await table();
    await user.click(screen.getAllByRole("button", { name: "New role" })[0]);
    const sheet = await screen.findByRole("dialog", { name: "New role" });
    await user.click(within(sheet).getByRole("button", { name: "Create role" }));
    expect(within(sheet).getByText("Enter a name.")).toBeInTheDocument();
    expect(within(sheet).getByText("Add at least one environment.")).toBeInTheDocument();
    expect(within(sheet).getByText("Choose at least one action.")).toBeInTheDocument();
    expect(within(sheet).getByRole("textbox", { name: "Name" })).toHaveAttribute("aria-invalid", "true");

    await user.type(within(sheet).getByRole("textbox", { name: "Name" }), "viewer");
    await user.click(within(sheet).getByRole("button", { name: "Create role" }));
    expect(within(sheet).getByText("A role with this name already exists.")).toBeInTheDocument();
    await user.clear(within(sheet).getByRole("textbox", { name: "Name" }));
    await user.type(within(sheet).getByRole("textbox", { name: "Name" }), "Auditor");
    await user.type(within(sheet).getByRole("textbox", { name: "Description" }), "Looks around");
    await user.type(within(sheet).getByRole("textbox", { name: "Environments" }), "QA{Enter}");
    await user.click(within(sheet).getByRole("checkbox", { name: "Annotate on Builds" }));
    expect(within(sheet).getByRole("checkbox", { name: "Read on Builds" })).toBeChecked();
    await user.click(within(sheet).getByRole("checkbox", { name: "Read on Repositories" }));

    await user.click(within(sheet).getByRole("button", { name: "Create role" }));
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("Unknown environments: QA");
    await user.click(within(sheet).getByRole("button", { name: "Remove environment QA" }));
    await user.type(within(sheet).getByRole("textbox", { name: "Environments" }), "DEV{Enter}");
    await user.click(within(sheet).getByRole("button", { name: "Create role" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("Role Auditor was created.")).toBeInTheDocument();
    expect(await rowOf("Auditor")).toBeInTheDocument();
    const created = state.roles.find((r) => r.name === "Auditor");
    expect(created).toMatchObject({ description: "Looks around", type: "CUSTOM_GLOBAL", environments: ["DEV"] });
    expect([...(created?.actions ?? [])].sort()).toEqual(["ANNOTATE_BUILD", "READ_BUILD", "READ_REPOSITORY"]);
  });

  it("edits a custom role with a PUT only when something changed", async () => {
    const user = userEvent.setup();
    renderApp("/admin/roles");
    await user.click(await screen.findByRole("button", { name: "Release manager" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit role Release manager" });
    expect(await within(sheet).findByRole("textbox", { name: "Description" })).toHaveValue("Promotes release bundles to production");
    expect(within(sheet).queryByRole("textbox", { name: "Name" })).not.toBeInTheDocument();
    expect(within(sheet).getByRole("list", { name: "Other actions (kept as they are)" })).toHaveTextContent("TRIGGER_PIPELINE");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(within(sheet).getByText("Nothing changed.")).toBeInTheDocument();
    expect(state.roleCalls).toEqual([]);

    await user.click(within(sheet).getByRole("checkbox", { name: "Delete on Release bundles" }));
    server.use(http.put("*/access/api/v1/roles/:name", () => fail(403, "Not allowed")));
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("Not allowed");
    server.resetHandlers();
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("Role Release manager was saved.")).toBeInTheDocument();
    expect(state.roleCalls).toEqual(["put:Release manager"]);
    const saved = state.roles.find((r) => r.name === "Release manager");
    expect(saved?.type).toBe("CUSTOM_GLOBAL");
    expect(saved?.actions).toEqual(expect.arrayContaining(["DELETE_RELEASE_BUNDLE", "TRIGGER_PIPELINE"]));
  });

  it("opens predefined roles read-only without edit or delete", async () => {
    const user = userEvent.setup();
    renderApp("/admin/roles");
    await table();
    await chooseMenuItem("Actions for Viewer", "View");
    expect(screen.queryByRole("menuitem", { name: "Delete" })).not.toBeInTheDocument();
    const sheet = await screen.findByRole("dialog", { name: "Role Viewer" });
    expect(await within(sheet).findByRole("note")).toHaveTextContent("cannot be changed or deleted");
    expect(within(sheet).getByRole("checkbox", { name: "Read on Builds" })).toBeDisabled();
    expect(within(sheet).getByRole("checkbox", { name: "Read on Builds" })).toBeChecked();
    expect(within(sheet).queryByRole("button", { name: "Save" })).not.toBeInTheDocument();
    await user.click(within(sheet).getAllByRole("button", { name: "Close" })[0]);
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("shows an error with retry when a role cannot be loaded", async () => {
    const user = userEvent.setup();
    let broken = true;
    server.use(http.get("*/access/api/v1/roles/:name", () => (broken ? fail(500, "Role store unavailable") : undefined)));
    renderApp("/admin/roles");
    await user.click(await screen.findByRole("button", { name: "Release manager" }));
    const sheet = await screen.findByRole("dialog");
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("Role store unavailable");
    broken = false;
    await user.click(within(sheet).getByRole("button", { name: "Retry" }));
    expect(await within(sheet).findByRole("textbox", { name: "Description" })).toBeInTheDocument();
  });

  it("deletes a custom role and keeps the dialog open on a refusal", async () => {
    state.roles.push({ name: "In use", type: "CUSTOM_GLOBAL", environments: ["DEV"], actions: ["READ_BUILD"] });
    renderApp("/admin/roles");
    await table();
    let user = await chooseMenuItem("Actions for In use", "Delete");
    let dialog = await screen.findByRole("alertdialog", { name: "Delete role In use?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("assigned in projects");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));

    user = await chooseMenuItem("Actions for Release manager", "Delete");
    dialog = await screen.findByRole("alertdialog", { name: "Delete role Release manager?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Role Release manager was deleted.")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("button", { name: "Release manager" })).not.toBeInTheDocument());
    expect(state.roleCalls).toEqual(["delete:Release manager"]);
  });

  it("shows loading, then error with retry", async () => {
    const user = userEvent.setup();
    let broken = true;
    server.use(http.get("*/access/api/v1/roles", () => (broken ? fail(500, "Access is down") : undefined)));
    renderApp("/admin/roles");
    expect(await screen.findByText("Loading…")).toBeInTheDocument();
    expect(await screen.findByRole("alert")).toHaveTextContent("Access is down");
    broken = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await namesShown()).toHaveLength(3);
  });

  it("shows an empty state, and an empty custom tab", async () => {
    const user = userEvent.setup();
    state.roles = [];
    const view = renderApp("/admin/roles");
    expect(await screen.findByText("No roles yet")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "New role" })).toHaveLength(2);
    view.unmount();

    state.roles = state.roles.concat({ name: "Viewer", type: "PREDEFINED", environments: ["DEV"], actions: ["READ_BUILD"] });
    renderApp("/admin/roles");
    await table();
    await user.click(screen.getByRole("tab", { name: /Custom/ }));
    expect(await screen.findByText("There are no roles of this type.")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "New role" })).toHaveLength(2);
  });

  it("hides the page and its nav item from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/admin/roles");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: "New role" })).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Roles" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/roles", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Rollen" })).toBeInTheDocument();
    expect(await screen.findByRole("tab", { name: /Eigen/ })).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Rollen zoeken" })).toBeInTheDocument();
    const row = (await screen.findByRole("button", { name: "Release manager" })).closest("tr") as HTMLElement;
    expect(within(row).getByText("Distribueren")).toBeInTheDocument();
  });
});
