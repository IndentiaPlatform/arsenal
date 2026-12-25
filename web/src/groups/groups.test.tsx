import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { buildGroupRow, emptyGroupDraft, externalRealmOf, groupCreateBody, groupDraftOf, groupPatch, groupProblems, matchesGroup } from "./model";

const table = async () => within(await screen.findByRole("region", { name: "Groups" })).findByRole("table");
const namesShown = async () =>
  within(await table())
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0].textContent);
const rowOf = async (name: string) => (await screen.findByRole("button", { name })).closest("tr") as HTMLElement;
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

describe("group model", () => {
  it("builds rows from the details, with external source and member count", () => {
    expect(buildGroupRow("x", undefined)).toEqual({ name: "x", description: "", autoJoin: false, admin: false, externalRealm: "", members: undefined, failed: false });
    expect(buildGroupRow("x", undefined, true).failed).toBe(true);
    const row = buildGroupRow("ops", { name: "ops", description: "Ops", auto_join: true, realm: "ldap", members: ["a", "b"] });
    expect(row).toMatchObject({ autoJoin: true, externalRealm: "ldap", members: 2 });
    expect(externalRealmOf({ realm: "internal" })).toBe("");
    expect(externalRealmOf({ realm: "internal", external_id: "id-1" })).toBe("external");
    expect(matchesGroup(row, " OP")).toBe(true);
    expect(matchesGroup(row, "zz")).toBe(false);
  });

  it("checks drafts and builds the create body and minimal edits", () => {
    expect(groupProblems(emptyGroupDraft(), true)).toEqual({ name: "required" });
    expect(groupProblems({ ...emptyGroupDraft(), name: "a/b", autoJoin: true, admin: true }, true)).toEqual({ name: "invalid", autoJoin: "adminAutoJoin" });
    expect(groupProblems(emptyGroupDraft(), false)).toEqual({});
    expect(groupCreateBody({ name: " g ", description: " d ", autoJoin: true, admin: false, members: ["u"] })).toEqual({
      name: "g",
      description: "d",
      auto_join: true,
      admin_privileges: false,
      members: ["u"],
    });
    const before = groupDraftOf({ name: "g", description: "d", members: ["u"] });
    expect(groupPatch(before, before)).toBeUndefined();
    expect(groupPatch(before, { ...before, admin: true, description: "e " })).toEqual({ admin_privileges: true, description: "e" });
  });
});

describe("groups page", () => {
  it("lists groups with auto-join, admin, source and member count; sorts and searches", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/groups");
    expect(await screen.findByRole("heading", { level: 1, name: "Groups" })).toBeInTheDocument();
    expect(await namesShown()).toEqual(["readers", "developers", "deployers", "platform-admins", "ops-team"]);
    const readers = await rowOf("readers");
    expect(await within(readers).findByText("New users")).toBeInTheDocument();
    expect(within(readers).getByText("3")).toBeInTheDocument();
    expect(within(await rowOf("platform-admins")).getByText("Admin")).toBeInTheDocument();
    expect(within(await rowOf("ops-team")).getByText("External (ldap)")).toBeInTheDocument();
    expect(within(await rowOf("developers")).getByText("Internal")).toBeInTheDocument();
    expect(screen.getByText("5 groups")).toBeInTheDocument();

    await user.click(within(await table()).getByRole("button", { name: "Sort name" }));
    expect(await namesShown()).toEqual(["deployers", "developers", "ops-team", "platform-admins", "readers"]);

    await user.type(screen.getByRole("textbox", { name: "Search groups" }), "BUILD");
    expect(await namesShown()).toEqual(["deployers"]);
    expect(router.state.location.search).toBe("?q=BUILD");
    expect(screen.getByText("1 of 5 groups")).toBeInTheDocument();
    await user.clear(screen.getByRole("textbox", { name: "Search groups" }));
    await user.type(screen.getByRole("textbox", { name: "Search groups" }), "nothing");
    expect(await screen.findByText("No matching groups")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(await namesShown()).toHaveLength(5);
  });

  it("follows the list cursor and marks rows whose details fail", async () => {
    const user = userEvent.setup();
    state.groupsPageSize = 2;
    state.brokenGroups = ["developers"];
    renderApp("/admin/groups");
    expect(await namesShown()).toEqual(["readers", "developers", "deployers", "platform-admins", "ops-team"]);
    expect(await within(await rowOf("developers")).findByText("Details could not be loaded")).toBeInTheDocument();
    expect(screen.getByRole("note")).toHaveTextContent("The details of 1 group(s) could not be loaded.");
    state.brokenGroups = [];
    await user.click(within(screen.getByRole("note")).getByRole("button", { name: "Retry" }));
    expect(await within(await rowOf("developers")).findByText("Application developers")).toBeInTheDocument();
    expect(screen.queryByRole("note")).not.toBeInTheDocument();
  });

  it("creates a group after checking the form", async () => {
    const user = userEvent.setup();
    renderApp("/admin/groups");
    await table();
    await user.click(screen.getByRole("button", { name: "New group" }));
    const sheet = await screen.findByRole("dialog", { name: "New group" });
    await user.click(within(sheet).getByRole("button", { name: "Create group" }));
    expect(within(sheet).getByText("Enter a group name.")).toBeInTheDocument();
    expect(within(sheet).getByRole("textbox", { name: "Group name" })).toHaveAttribute("aria-invalid", "true");

    await user.type(within(sheet).getByRole("textbox", { name: "Group name" }), "qa");
    await user.type(within(sheet).getByRole("textbox", { name: "Description" }), "Testers");
    await user.click(within(sheet).getByRole("switch", { name: "Add new users automatically" }));
    await user.click(within(sheet).getByRole("switch", { name: "Administrator privileges" }));
    expect(within(sheet).getByText("A group with administrator privileges cannot add new users automatically.")).toBeInTheDocument();
    await user.click(within(sheet).getByRole("switch", { name: "Administrator privileges" }));
    await user.type(within(sheet).getByRole("textbox", { name: "Members" }), "dev{Enter}");
    await user.type(within(sheet).getByRole("textbox", { name: "Members" }), "olga");
    await user.click(within(sheet).getByRole("button", { name: "Add member" }));
    await user.click(within(sheet).getByRole("button", { name: "Remove member olga" }));
    // The permissions section is only for existing groups.
    expect(within(sheet).queryByRole("heading", { name: "Permissions" })).not.toBeInTheDocument();
    await user.click(within(sheet).getByRole("button", { name: "Create group" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("Group qa was created.")).toBeInTheDocument();
    expect(await rowOf("qa")).toBeInTheDocument();
    expect(state.groups.find((g) => g.name === "qa")).toMatchObject({ description: "Testers", auto_join: true, admin_privileges: false, members: ["dev"] });
  });

  it("shows a refusal of a duplicate name in the drawer", async () => {
    const user = userEvent.setup();
    renderApp("/admin/groups");
    await table();
    await user.click(screen.getByRole("button", { name: "New group" }));
    const sheet = await screen.findByRole("dialog", { name: "New group" });
    await user.type(within(sheet).getByRole("textbox", { name: "Group name" }), "readers");
    await user.click(within(sheet).getByRole("button", { name: "Create group" }));
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("Group 'readers' already exists");
  });

  it("edits a group, sending only what changed, and lists the permissions naming it", async () => {
    const user = userEvent.setup();
    renderApp("/admin/groups");
    await user.click(await screen.findByRole("button", { name: "deployers" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit deployers" });
    expect(await within(sheet).findByRole("textbox", { name: "Description" })).toHaveValue("Build servers that publish releases");
    expect(within(sheet).queryByRole("textbox", { name: "Group name" })).not.toBeInTheDocument();
    const perms = within(sheet).getByRole("region", { name: "Permissions" });
    expect(await within(perms).findByRole("cell", { name: "ci-deploy" })).toBeInTheDocument();
    expect(within(perms).getByText("libs-release-local, libs-snapshot-local")).toBeInTheDocument();
    expect(within(perms).getByText("delete")).toBeInTheDocument();

    await user.click(within(sheet).getByRole("button", { name: "Remove member ci-bot" }));
    await user.type(within(sheet).getByRole("textbox", { name: "Members" }), "dev{Enter}");
    await user.click(within(sheet).getByRole("switch", { name: "Administrator privileges" }));

    server.use(http.patch("*/access/api/v2/groups/deployers", () => fail(403, "Not allowed")));
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("Not allowed");
    server.resetHandlers();

    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("Group deployers was saved.")).toBeInTheDocument();
    expect(state.groupCalls).toEqual(["patch:deployers:admin_privileges", "members:deployers:+dev,-ci-bot"]);
    expect(await within(await rowOf("deployers")).findByText("Admin")).toBeInTheDocument();
  });

  it("shows the permission states and an external-group note", async () => {
    const user = userEvent.setup();
    renderApp("/admin/groups");
    await user.click(await screen.findByRole("button", { name: "ops-team" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit ops-team" });
    expect(await within(sheet).findByRole("note")).toHaveTextContent("This group comes from ldap");
    expect(await within(sheet).findByText("No permission grants this group anything.")).toBeInTheDocument();
    await user.click(within(sheet).getByRole("button", { name: "Close" }));

    let broken = true;
    server.use(http.get("*/artifactory/api/v2/security/permissions/groups/developers", () => (broken ? fail(500, "Permissions down") : undefined)));
    await user.click(await screen.findByRole("button", { name: "developers" }));
    const second = await screen.findByRole("dialog", { name: "Edit developers" });
    const perms = within(second).getByRole("region", { name: "Permissions" });
    expect(await within(perms).findByRole("alert")).toHaveTextContent("Permissions down");
    broken = false;
    await user.click(within(perms).getByRole("button", { name: "Retry" }));
    expect(await within(perms).findByText("No permission grants this group anything.")).toBeInTheDocument();
  });

  it("shows an error with retry when a group cannot be loaded for editing", async () => {
    const user = userEvent.setup();
    state.brokenGroups = ["readers"];
    renderApp("/admin/groups");
    await user.click(await screen.findByRole("button", { name: "readers" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit readers" });
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("Group store unavailable");
    state.brokenGroups = [];
    await user.click(within(sheet).getByRole("button", { name: "Retry" }));
    expect(await within(sheet).findByRole("textbox", { name: "Description" })).toHaveValue("Read access to every repository");
  });

  it("deletes a group and keeps the dialog open on a refusal", async () => {
    renderApp("/admin/groups");
    await table();
    let user = await chooseMenuItem("Actions for readers", "Delete");
    let dialog = await screen.findByRole("alertdialog", { name: "Delete group readers?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("used by permission targets");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));

    user = await chooseMenuItem("Actions for developers", "Delete");
    dialog = await screen.findByRole("alertdialog", { name: "Delete group developers?" });
    expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Group developers was deleted.")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("button", { name: "developers" })).not.toBeInTheDocument());
    expect(state.groups.map((g) => g.name)).not.toContain("developers");
  });

  it("shows loading, then error with retry", async () => {
    const user = userEvent.setup();
    let broken = true;
    server.use(http.get("*/access/api/v2/groups", () => (broken ? fail(500, "Access is down") : undefined)));
    renderApp("/admin/groups");
    expect(await screen.findByText("Loading…")).toBeInTheDocument();
    expect(await screen.findByRole("alert")).toHaveTextContent("Access is down");
    broken = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await namesShown()).toHaveLength(5);
  });

  it("shows an empty state with a New group action", async () => {
    state.groups = [];
    renderApp("/admin/groups");
    expect(await screen.findByText("No groups yet")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "New group" })).toHaveLength(2);
  });

  it("hides the page from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/admin/groups");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: "New group" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/groups", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Groepen" })).toBeInTheDocument();
    expect(await screen.findByText("Extern (ldap)")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Groepen zoeken" })).toBeInTheDocument();
  });
});
