import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  addPrincipal,
  addValue,
  buildPermissionRow,
  effectiveActions,
  effectiveRows,
  emptyPermissionDraft,
  matchesPermission,
  permissionChanges,
  permissionCreateBody,
  permissionDraftOf,
  permissionProblems,
  toggleAction,
} from "./model";

const table = async () => within(await screen.findByRole("region", { name: "Permissions" })).findByRole("table");
const namesShown = async () =>
  within(await table())
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0].textContent);
const rowOf = async (name: string) => (await screen.findByRole("link", { name })).closest("tr") as HTMLElement;
const fail = (status: number, message: string) => HttpResponse.json({ errors: [{ status, message }] }, { status });
const steps = () => screen.getByRole("navigation", { name: "Permission steps" });
const cont = () => screen.getByRole("button", { name: /^(Continue|Create permission|Save)$/ });

/** Radix menus: focus and press Enter (they open on pointerdown, see UI-GAPS 2.5). */
async function chooseMenuItem(menu: string, item: string) {
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: menu });
  trigger.focus();
  await user.keyboard("{Enter}");
  await user.click(await screen.findByRole("menuitem", { name: item }));
  return user;
}

describe("permission model", () => {
  it("derives effective actions and toggles with what they bring", () => {
    expect(effectiveActions("artifact", ["WRITE"])).toEqual(["READ", "ANNOTATE", "WRITE"]);
    expect(effectiveActions("build", ["MANAGE", "SCAN"])).toEqual(["READ", "ANNOTATE", "WRITE", "DELETE", "MANAGE"]);
    expect(effectiveActions("destination", ["READ", "DISTRIBUTE"])).toEqual(["DISTRIBUTE"]);
    expect(toggleAction("artifact", [], "DELETE", true)).toEqual(["READ", "ANNOTATE", "WRITE", "DELETE"]);
    expect(toggleAction("artifact", ["READ", "ANNOTATE", "WRITE", "DELETE"], "WRITE", false)).toEqual(["READ", "ANNOTATE"]);
    expect(toggleAction("artifact", ["READ", "SCAN"], "READ", false)).toEqual([]);
  });

  it("reads a permission into a draft and back", () => {
    const d = permissionDraftOf({
      name: "p",
      resources: {
        artifact: {
          actions: { users: { dev: ["write"] }, groups: { g: ["READ"] } },
          targets: { "ANY LOCAL": { include_patterns: ["a/**"] }, "npm-remote": { include_patterns: ["b/**"] } },
        },
      },
    });
    expect(d.resources.artifact).toEqual({ enabled: true, targets: ["ANY LOCAL", "npm-remote"], include: ["a/**"], exclude: [], mixedPatterns: true });
    expect(d.resources.build.enabled).toBe(false);
    expect(d.users).toEqual([{ name: "dev", actions: { artifact: ["READ", "ANNOTATE", "WRITE"] } }]);
    expect(permissionCreateBody(d).resources?.artifact?.targets).toEqual({
      "ANY LOCAL": { include_patterns: ["a/**"], exclude_patterns: [] },
      "npm-remote": { include_patterns: ["a/**"], exclude_patterns: [] },
    });
    // Mixed patterns are rewritten even when nothing else changed.
    expect(permissionChanges(d, d).map((c) => c.type)).toEqual(["artifact"]);
  });

  it("checks drafts, lists changes and effective rows", () => {
    const empty = emptyPermissionDraft();
    expect(permissionProblems(empty, true)).toEqual({ name: "required", targets: { artifact: "required" } });
    const off = { ...empty, name: "a:b", resources: { ...empty.resources, artifact: { ...empty.resources.artifact, enabled: false } } };
    expect(permissionProblems(off, true)).toEqual({ name: "invalid", resources: "none" });
    expect(addValue(["x"], " x ")).toEqual(["x"]);
    expect(addPrincipal([], " dev ", "destination")).toEqual([{ name: "dev", actions: { destination: ["DISTRIBUTE"] } }]);

    const before = permissionDraftOf({ name: "p", resources: { build: { targets: { b: {} }, actions: { users: { u: ["READ"] } } } } });
    expect(permissionChanges(before, before)).toEqual([]);
    const after = {
      ...before,
      resources: { ...before.resources, build: { ...before.resources.build, enabled: false }, artifact: { ...before.resources.artifact, enabled: true, targets: ["ANY"] } },
      groups: [{ name: "g", actions: { artifact: ["READ" as const] } }],
    };
    expect(permissionChanges(before, after)).toEqual([
      { type: "artifact", op: "put", body: { actions: { users: {}, groups: { g: ["READ"] } }, targets: { ANY: { include_patterns: ["**"], exclude_patterns: [] } } } },
      { type: "build", op: "delete" },
    ]);
    expect(effectiveRows(after)).toEqual([
      { kind: "users", name: "u", grants: [] },
      { kind: "groups", name: "g", grants: [{ type: "artifact", actions: ["READ"] }] },
    ]);
  });

  it("builds list rows and matches names and repositories", () => {
    expect(buildPermissionRow("x", undefined, true)).toEqual({ name: "x", types: [], repositories: [], users: undefined, groups: undefined, failed: true });
    const row = buildPermissionRow("x", {
      name: "x",
      resources: { artifact: { targets: { "npm-remote": {} }, actions: { users: { a: [] }, groups: { g: [] } } }, build: { actions: { users: { a: [], b: [] } } } },
    });
    expect(row).toMatchObject({ types: ["artifact", "build"], repositories: ["npm-remote"], users: 2, groups: 1 });
    expect(matchesPermission(row, "NPM")).toBe(true);
    expect(matchesPermission(row, "zz")).toBe(false);
  });
});

describe("permissions page", () => {
  it("lists permissions with resources, repositories and principal counts; sorts and searches", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/permissions");
    expect(await screen.findByRole("heading", { level: 1, name: "Permissions" })).toBeInTheDocument();
    expect(await namesShown()).toEqual(["release-admins", "readers", "acme-deployers", "npm-cache", "ci-deploy", "build-publishers"]);
    const ci = await rowOf("ci-deploy");
    expect(await within(ci).findByText("libs-release-local, libs-snapshot-local")).toBeInTheDocument();
    expect(within(ci).getByText("Repositories")).toBeInTheDocument();
    const builds = await rowOf("build-publishers");
    expect(await within(builds).findByText("Builds")).toBeInTheDocument();
    expect(within(builds).getAllByText("1")).toHaveLength(2);
    expect(screen.getByText("6 permissions")).toBeInTheDocument();

    await user.click(within(await table()).getByRole("button", { name: "Sort name" }));
    expect((await namesShown())[0]).toBe("acme-deployers");

    await user.type(screen.getByRole("textbox", { name: "Search permissions" }), "LIBS-");
    expect(await namesShown()).toEqual(["ci-deploy", "release-admins"]);
    expect(router.state.location.search).toBe("?q=LIBS-");
    expect(screen.getByText("2 of 6 permissions")).toBeInTheDocument();
    await user.clear(screen.getByRole("textbox", { name: "Search permissions" }));
    await user.type(screen.getByRole("textbox", { name: "Search permissions" }), "nothing");
    expect(await screen.findByText("No matching permissions")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(await namesShown()).toHaveLength(6);
  });

  it("follows the list cursor and marks rows whose details fail", async () => {
    const user = userEvent.setup();
    state.permissionsPageSize = 2;
    state.brokenPermissions = ["npm-cache"];
    renderApp("/admin/permissions");
    expect(await namesShown()).toHaveLength(6);
    expect(await within(await rowOf("npm-cache")).findByText("Details could not be loaded")).toBeInTheDocument();
    expect(screen.getByRole("note")).toHaveTextContent("The details of 1 permission(s) could not be loaded.");
    state.brokenPermissions = [];
    await user.click(within(screen.getByRole("note")).getByRole("button", { name: "Retry" }));
    expect(await within(await rowOf("npm-cache")).findByText("npm-remote")).toBeInTheDocument();
  });

  it("falls back to the read-only list when the access service does not serve permissions", async () => {
    state.permissionsServed = false;
    renderApp("/admin/permissions");
    expect(await screen.findByRole("note")).toHaveTextContent("can only be viewed");
    expect(await namesShown()).toHaveLength(6);
    expect(screen.queryByRole("link", { name: "readers" })).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "New permission" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Actions for readers" })).not.toBeInTheDocument();
  });

  it("creates a permission through the wizard and shows the effective actions first", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/permissions");
    await table();
    await user.click(screen.getByRole("link", { name: "New permission" }));
    expect(await screen.findByRole("heading", { level: 1, name: "New permission" })).toBeInTheDocument();
    // The blank form names no problems yet; Continue stays closed until it is valid.
    expect(screen.queryByText("Enter a permission name.")).not.toBeInTheDocument();
    expect(screen.queryByText("Add at least one target.")).not.toBeInTheDocument();
    expect(cont()).toBeDisabled();
    // Later steps stay closed while Resources is invalid.
    await user.click(within(steps()).getByRole("button", { name: /Review/ }));
    expect(screen.getByRole("heading", { level: 2, name: "Resources" })).toBeInTheDocument();

    // Once edited, an emptied name and a section without targets are named.
    await user.type(screen.getByRole("textbox", { name: "Permission name" }), "x");
    await user.clear(screen.getByRole("textbox", { name: "Permission name" }));
    expect(screen.getByText("Enter a permission name.")).toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: "Any remote repository" }));
    await user.click(screen.getByRole("checkbox", { name: "Any remote repository" }));
    expect(screen.getByText("Add at least one target.")).toBeInTheDocument();
    await user.type(screen.getByRole("textbox", { name: "Permission name" }), "qa-read");
    await user.click(screen.getByRole("checkbox", { name: "Any local repository" }));
    await user.type(screen.getByRole("textbox", { name: "Repositories" }), "npm-remote{Enter}");
    await user.type(screen.getByRole("textbox", { name: "Include patterns" }), "org/**{Enter}");
    await user.click(screen.getByRole("button", { name: "Remove pattern **" }));
    await user.type(screen.getByRole("textbox", { name: "Exclude patterns" }), "**/*.tmp");
    await user.click(screen.getAllByRole("button", { name: "Add pattern" })[1]);
    await user.click(screen.getByRole("switch", { name: "Include Builds" }));
    expect(screen.getByRole("list", { name: "Build-info repositories" })).toHaveTextContent("artifactory-build-info");
    await user.click(cont());

    expect(screen.getByRole("heading", { level: 2, name: "Users" })).toBeInTheDocument();
    await user.type(screen.getByRole("textbox", { name: "Users" }), "dev{Enter}");
    expect(screen.getByRole("checkbox", { name: "Read on Repositories for dev" })).toBeChecked();
    await user.click(screen.getByRole("checkbox", { name: "Delete/Overwrite on Repositories for dev" }));
    expect(screen.getByRole("checkbox", { name: "Deploy/Cache on Repositories for dev" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Annotate on Repositories for dev" })).toBeChecked();
    await user.type(screen.getByRole("textbox", { name: "Users" }), "olga{Enter}");
    await user.click(screen.getByRole("checkbox", { name: "Read on Repositories for olga" }));
    await user.click(cont());

    await user.type(screen.getByRole("textbox", { name: "Groups" }), "readers{Enter}");
    await user.click(screen.getByRole("checkbox", { name: "Manage on Builds for readers" }));
    await user.click(cont());

    const effective = screen.getByRole("region", { name: "Effective actions" });
    const devRow = within(effective).getByRole("rowheader", { name: /dev/ }).closest("tr") as HTMLElement;
    expect(within(devRow).getAllByText(/Read|Annotate|Deploy\/Cache|Delete\/Overwrite/)).toHaveLength(4);
    expect(within(within(effective).getByRole("rowheader", { name: /olga/ })).getByText("No actions: not saved")).toBeInTheDocument();
    expect(within(within(effective).getByRole("rowheader", { name: /readers/ }).closest("tr") as HTMLElement).getByText("Manage")).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Resources" })).toHaveTextContent("ANY LOCAL, npm-remote · include org/**; exclude **/*.tmp");

    await user.click(cont());
    expect(await screen.findByText("Permission qa-read was created.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/admin/permissions");
    const created = state.permissions.find((p) => p.name === "qa-read");
    expect(created?.resources?.artifact).toEqual({
      actions: { users: { dev: ["READ", "ANNOTATE", "WRITE", "DELETE"] }, groups: { readers: ["READ"] } },
      targets: {
        "ANY LOCAL": { include_patterns: ["org/**"], exclude_patterns: ["**/*.tmp"] },
        "npm-remote": { include_patterns: ["org/**"], exclude_patterns: ["**/*.tmp"] },
      },
    });
    expect(created?.resources?.build?.actions?.groups).toEqual({ readers: ["READ", "ANNOTATE", "WRITE", "DELETE", "MANAGE"] });
    // A long multi-step flow: allow for a loaded machine.
  }, 20_000);

  it("shows a refusal of the server on the review step", async () => {
    const user = userEvent.setup();
    renderApp("/admin/permissions/new");
    await user.type(await screen.findByRole("textbox", { name: "Permission name" }), "bad");
    await user.type(screen.getByRole("textbox", { name: "Repositories" }), "nope-local{Enter}");
    await user.click(within(steps()).getByRole("button", { name: /Review/ }));
    await user.click(cont());
    expect(await screen.findByRole("alert")).toHaveTextContent("Repository 'nope-local' does not exist");
    expect(state.permissions.some((p) => p.name === "bad")).toBe(false);
  });

  it("edits a permission and sends only the resource types that changed", async () => {
    const user = userEvent.setup();
    renderApp("/admin/permissions");
    await user.click(await screen.findByRole("link", { name: "acme-deployers" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Edit acme-deployers" })).toBeInTheDocument();
    expect(await screen.findByRole("checkbox", { name: "Any local repository" })).toBeChecked();
    expect(screen.getByRole("list", { name: "Include patterns" })).toHaveTextContent("org/acme/**");
    await user.click(screen.getByRole("switch", { name: "Include Builds" }));
    await user.click(within(steps()).getByRole("button", { name: /Users/ }));
    expect(screen.getByRole("checkbox", { name: "Deploy/Cache on Repositories for dev" })).toBeChecked();
    await user.click(screen.getByRole("checkbox", { name: "Read on Builds for dev" }));
    await user.click(within(steps()).getByRole("button", { name: /Review/ }));
    await user.click(cont());
    expect(await screen.findByText("Permission acme-deployers was saved.")).toBeInTheDocument();
    expect(state.permissionCalls).toEqual(["put:acme-deployers:build"]);
    expect(state.permissions.find((p) => p.name === "acme-deployers")?.resources?.build?.actions?.users).toEqual({ dev: ["READ"] });

    await user.click(await screen.findByRole("link", { name: "build-publishers" }));
    await user.click(await screen.findByRole("switch", { name: "Include Builds" }));
    await user.click(screen.getByRole("switch", { name: "Include Repositories" }));
    await user.click(screen.getByRole("checkbox", { name: "Any repository" }));
    await user.click(within(steps()).getByRole("button", { name: /Review/ }));
    await user.click(cont());
    expect(await screen.findByText("Permission build-publishers was saved.")).toBeInTheDocument();
    expect(state.permissionCalls.slice(1)).toEqual(["put:build-publishers:artifact", "delete:build-publishers:build"]);
    // A long multi-step flow: allow for a loaded machine.
  }, 20_000);

  it("says when nothing changed and names the resource type of a refusal", async () => {
    const user = userEvent.setup();
    renderApp("/admin/permissions/readers");
    expect(await screen.findByRole("checkbox", { name: "Any repository" })).toBeChecked();
    await user.click(within(steps()).getByRole("button", { name: /Review/ }));
    await user.click(cont());
    expect(await screen.findByText("Nothing changed.")).toBeInTheDocument();
    expect(state.permissionCalls).toEqual([]);

    await user.click(screen.getByRole("link", { name: "Back to permissions" }));
    await user.click(await screen.findByRole("link", { name: "ci-deploy" }));
    await user.type(await screen.findByRole("textbox", { name: "Repositories" }), "nope-local{Enter}");
    await user.click(within(steps()).getByRole("button", { name: /Review/ }));
    await user.click(cont());
    expect(await screen.findByRole("alert")).toHaveTextContent("Repositories: Repository 'libs-snapshot-local' does not exist");
    expect(screen.getByRole("heading", { level: 1, name: "Edit ci-deploy" })).toBeInTheDocument();
    // A long multi-step flow: allow for a loaded machine.
  }, 20_000);

  it("shows not found for an unknown permission", async () => {
    renderApp("/admin/permissions/ghost");
    expect(await screen.findByText("Permission ghost does not exist.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Delete" })).not.toBeInTheDocument();
  });

  it("shows a load error with retry on the edit page", async () => {
    const user = userEvent.setup();
    state.brokenPermissions = ["readers"];
    renderApp("/admin/permissions/readers");
    expect(await screen.findByRole("alert")).toHaveTextContent("Permission store unavailable");
    state.brokenPermissions = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("checkbox", { name: "Any repository" })).toBeChecked();
  });

  it("deletes from the list, keeping the dialog open on a refusal, and from the edit page", async () => {
    renderApp("/admin/permissions");
    await table();
    let user = await chooseMenuItem("Actions for readers", "Delete");
    let dialog = await screen.findByRole("alertdialog", { name: "Delete permission readers?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("protected");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));

    user = await chooseMenuItem("Actions for npm-cache", "Delete");
    dialog = await screen.findByRole("alertdialog", { name: "Delete permission npm-cache?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Permission npm-cache was deleted.")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("link", { name: "npm-cache" })).not.toBeInTheDocument());

    await user.click(screen.getByRole("link", { name: "ci-deploy" }));
    await user.click(await screen.findByRole("button", { name: "Delete" }));
    dialog = await screen.findByRole("alertdialog", { name: "Delete permission ci-deploy?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Permission ci-deploy was deleted.")).toBeInTheDocument();
    expect(state.permissionCalls).toEqual(["delete:npm-cache", "delete:ci-deploy"]);
  });

  it("opens the editor from the row menu", async () => {
    const { router } = renderApp("/admin/permissions");
    await table();
    await chooseMenuItem("Actions for npm-cache", "Edit");
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/permissions/npm-cache"));
  });

  it("shows loading, then error with retry", async () => {
    const user = userEvent.setup();
    let broken = true;
    server.use(http.get("*/access/api/v2/permissions", () => (broken ? fail(500, "Access is down") : undefined)));
    renderApp("/admin/permissions");
    expect(await screen.findByText("Loading…")).toBeInTheDocument();
    expect(await screen.findByRole("alert")).toHaveTextContent("Access is down");
    broken = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await namesShown()).toHaveLength(6);
  });

  it("shows an empty state with a New permission action", async () => {
    state.permissions = [];
    renderApp("/admin/permissions");
    expect(await screen.findByText("No permissions yet")).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "New permission" })).toHaveLength(2);
  });

  it("hides the pages from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/admin/permissions/new");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("textbox", { name: "Permission name" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/permissions/new", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Nieuwe permissie" })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Elke lokale repository" })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Stappen van de permissie" })).toBeInTheDocument();
  });
});
