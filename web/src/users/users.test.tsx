import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { addGroup, buildUserRows, createBody, draftOf, draftProblems, emptyDraft, groupChanges, matchesUser, userPatch } from "./model";

const table = async () => within(await screen.findByRole("region", { name: "Users" })).findByRole("table");
const namesShown = async () =>
  within(await table())
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[1].textContent);
const rowOf = async (name: string) => (await screen.findByRole("button", { name })).closest("tr") as HTMLElement;

/** Radix menus: focus and press Enter (they open on pointerdown, see UI-GAPS 2.5). */
async function openMenu(label: string) {
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: label });
  trigger.focus();
  await user.keyboard("{Enter}");
  return user;
}
async function chooseMenuItem(menu: string, item: string) {
  const user = await openMenu(menu);
  await user.click(await screen.findByRole("menuitem", { name: item }));
  return user;
}

describe("user model", () => {
  it("joins the list with locked users and derives the status badges", () => {
    const rows = buildUserRows(
      [
        { username: "a", email: "a@x.test", realm: "internal", status: "enabled", admin: true },
        { username: "b", status: "password_expired" },
        { username: "c", status: "locked" },
        { username: "d", status: "disabled" },
      ],
      ["a"],
    );
    expect(rows.map((r) => [r.username, r.admin, r.states])).toEqual([
      ["a", true, ["locked"]],
      ["b", false, ["expired"]],
      ["c", false, ["locked"]],
      ["d", false, ["disabled"]],
    ]);
    expect(rows[1].email).toBe("");
    expect(matchesUser(rows[0], " X.TE ")).toBe(true);
    expect(matchesUser(rows[0], "zz")).toBe(false);
    expect(matchesUser(rows[0], "")).toBe(true);
  });

  it("checks drafts: name, e-mail and password rules differ for new users and edits", () => {
    expect(draftProblems(emptyDraft(), true)).toEqual({ username: "required", email: "required", password: "required" });
    expect(draftProblems({ ...emptyDraft(), username: "a b", email: "nope", password: "short" }, true)).toEqual({
      username: "invalid",
      email: "invalid",
      password: "short",
    });
    expect(draftProblems({ ...emptyDraft(), username: "ok", email: "o@k.test", internalPasswordDisabled: true }, true)).toEqual({});
    // Editing: the name is fixed and a blank password keeps the current one.
    expect(draftProblems({ ...emptyDraft(), email: "o@k.test" }, false)).toEqual({});
  });

  it("builds the create body and the minimal changes of an edit", () => {
    const d = { ...emptyDraft(), username: " ann ", email: " ann@x.test ", password: "secret123", groups: ["g"] };
    expect(createBody(d)).toEqual({
      username: "ann",
      email: "ann@x.test",
      password: "secret123",
      admin: false,
      disable_ui_access: false,
      internal_password_disabled: false,
      groups: ["g"],
    });
    expect(createBody({ ...d, password: "" })).not.toHaveProperty("password");
    const before = draftOf({ username: "ann", email: "ann@x.test", admin: false, groups: ["a", "b"] });
    expect(userPatch(before, before)).toBeUndefined();
    expect(userPatch(before, { ...before, admin: true, email: "new@x.test" })).toEqual({ admin: true, email: "new@x.test" });
    expect(groupChanges(["a", "b"], ["b", "c"])).toEqual({ add: ["c"], remove: ["a"] });
    expect(groupChanges(["a"], ["a"])).toBeUndefined();
    expect(addGroup(["a"], " b ")).toEqual(["a", "b"]);
    expect(addGroup(["a"], "a")).toEqual(["a"]);
    expect(addGroup(["a"], "  ")).toEqual(["a"]);
  });
});

describe("users page", () => {
  it("lists users with admin and status columns, sorts and searches by partial name or e-mail", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/users");
    expect(await screen.findByRole("heading", { level: 1, name: "Users" })).toBeInTheDocument();
    expect(await namesShown()).toEqual(["admin", "dev", "ci-bot", "jan.jansen", "olga"]);
    expect(within(await rowOf("admin")).getByText("Admin")).toBeInTheDocument();
    expect(within(await rowOf("dev")).getByText("Locked")).toBeInTheDocument();
    expect(within(await rowOf("jan.jansen")).getByText("Password expired")).toBeInTheDocument();
    expect(within(await rowOf("olga")).getByText("Disabled")).toBeInTheDocument();
    expect(within(await rowOf("ci-bot")).getByText("Active")).toBeInTheDocument();
    expect(screen.getByText("5 users")).toBeInTheDocument();

    await user.click(within(await table()).getByRole("button", { name: "Sort username" }));
    expect(await namesShown()).toEqual(["admin", "ci-bot", "dev", "jan.jansen", "olga"]);

    await user.type(screen.getByRole("textbox", { name: "Search users" }), "VOORBEELD");
    expect(await namesShown()).toEqual(["jan.jansen"]);
    expect(router.state.location.search).toBe("?q=VOORBEELD");
    expect(screen.getByText("1 of 5 users")).toBeInTheDocument();

    await user.clear(screen.getByRole("textbox", { name: "Search users" }));
    await user.type(screen.getByRole("textbox", { name: "Search users" }), "nobody");
    expect(await screen.findByText("No matching users")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(await namesShown()).toHaveLength(5);
  });

  it("follows the list cursor to read every user", async () => {
    state.usersPageSize = 2;
    renderApp("/admin/users");
    expect(await namesShown()).toEqual(["admin", "dev", "ci-bot", "jan.jansen", "olga"]);
  });

  it("creates a user after checking the form", async () => {
    const user = userEvent.setup();
    renderApp("/admin/users");
    await table();
    await user.click(screen.getByRole("button", { name: "New user" }));
    const sheet = await screen.findByRole("dialog", { name: "New user" });
    await user.click(within(sheet).getByRole("button", { name: "Create user" }));
    expect(within(sheet).getByText("Enter a user name.")).toBeInTheDocument();
    expect(within(sheet).getByText("Enter an e-mail address.")).toBeInTheDocument();
    expect(within(sheet).getByText("Enter a password, or disable the internal password.")).toBeInTheDocument();
    expect(within(sheet).getByRole("textbox", { name: "User name" })).toHaveAttribute("aria-invalid", "true");

    await user.type(within(sheet).getByRole("textbox", { name: "User name" }), "nina");
    await user.type(within(sheet).getByRole("textbox", { name: "E-mail" }), "nina@example.test");
    await user.type(within(sheet).getByLabelText("Password"), "short");
    expect(within(sheet).getByText("The password needs at least 8 characters.")).toBeInTheDocument();
    await user.clear(within(sheet).getByLabelText("Password"));
    await user.type(within(sheet).getByLabelText("Password"), "long-enough");
    await user.click(within(sheet).getByRole("switch", { name: "Administrator" }));
    await user.type(within(sheet).getByRole("textbox", { name: "Groups" }), "readers{Enter}");
    await user.type(within(sheet).getByRole("textbox", { name: "Groups" }), "ops");
    await user.click(within(sheet).getByRole("button", { name: "Add group" }));
    await user.click(within(sheet).getByRole("button", { name: "Remove group ops" }));
    await user.click(within(sheet).getByRole("button", { name: "Create user" }));

    expect(await screen.findByRole("status", { name: "" })).toHaveTextContent("User nina was created.");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(await rowOf("nina")).toBeInTheDocument();
    expect(state.users.find((u) => u.username === "nina")).toMatchObject({ email: "nina@example.test", admin: true, groups: ["readers"] });
    expect(state.passwords.nina).toBe("long-enough");
  });

  it("edits a user, sending only what changed, and shows server errors in the drawer", async () => {
    const user = userEvent.setup();
    renderApp("/admin/users");
    await user.click(await screen.findByRole("button", { name: "dev" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit dev" });
    const email = await within(sheet).findByRole("textbox", { name: "E-mail" });
    expect(email).toHaveValue("dev@example.test");
    expect(within(sheet).queryByRole("textbox", { name: "User name" })).not.toBeInTheDocument();
    await user.click(within(sheet).getByRole("button", { name: "Remove group readers" }));
    await user.type(within(sheet).getByRole("textbox", { name: "Groups" }), "admins{Enter}");
    await user.click(within(sheet).getByRole("switch", { name: "Disable UI access" }));
    await user.type(within(sheet).getByLabelText("New password"), "abc");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(within(sheet).getByText("The password needs at least 8 characters.")).toBeInTheDocument();
    await user.clear(within(sheet).getByLabelText("New password"));

    server.use(http.patch("*/access/api/v2/users/dev", () => HttpResponse.json({ errors: [{ status: 403, message: "Not allowed" }] }, { status: 403 })));
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("Not allowed");
    server.resetHandlers();

    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByText("User dev was saved.")).toBeInTheDocument();
    expect(state.users.find((u) => u.username === "dev")).toMatchObject({ disable_ui_access: true, groups: ["developers", "admins"] });
    expect(state.userCalls).toContain("groups:dev:+admins,-readers");
    expect(state.passwords.dev).toBeUndefined();
  });

  it("shows an error with retry when a user cannot be loaded for editing", async () => {
    const user = userEvent.setup();
    let fail = true;
    server.use(http.get("*/access/api/v2/users/olga", () => (fail ? HttpResponse.json({ errors: [{ status: 500, message: "boom" }] }, { status: 500 }) : undefined)));
    renderApp("/admin/users");
    await user.click(await screen.findByRole("button", { name: "olga" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit olga" });
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("boom");
    fail = false;
    await user.click(within(sheet).getByRole("button", { name: "Retry" }));
    expect(await within(sheet).findByRole("textbox", { name: "E-mail" })).toHaveValue("olga@example.test");
  });

  it("unlocks a locked user and expires a password from the row menu", async () => {
    renderApp("/admin/users");
    await table();
    await chooseMenuItem("Actions for dev", "Unlock");
    expect(await screen.findByText("dev was unlocked.")).toBeInTheDocument();
    expect(state.userCalls).toContain("unlock:dev");
    await waitFor(async () => expect(within(await rowOf("dev")).queryByText("Locked")).not.toBeInTheDocument());

    const user = await chooseMenuItem("Actions for ci-bot", "Expire password");
    const dialog = await screen.findByRole("alertdialog", { name: "Expire the password of ci-bot?" });
    await user.click(within(dialog).getByRole("button", { name: "Expire password" }));
    expect(await screen.findByText(/The password of ci-bot has expired/)).toBeInTheDocument();
    expect(state.userCalls).toContain("expire:ci-bot");
    expect(await within(await rowOf("ci-bot")).findByText("Password expired")).toBeInTheDocument();
  });

  it("deletes one user, or several selected ones, and keeps the dialog open on a refusal", async () => {
    renderApp("/admin/users");
    await table();
    // The signed-in user can neither be selected nor deleted.
    expect(screen.queryByRole("checkbox", { name: "Select admin" })).not.toBeInTheDocument();
    let user = await openMenu("Actions for admin");
    expect(screen.queryByRole("menuitem", { name: "Delete" })).not.toBeInTheDocument();
    await user.keyboard("{Escape}");

    user = await chooseMenuItem("Actions for olga", "Delete");
    let dialog = await screen.findByRole("alertdialog", { name: "Delete user olga?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Deleted: olga.")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("button", { name: "olga" })).not.toBeInTheDocument());

    await user.click(screen.getByRole("checkbox", { name: "Select all users shown" }));
    await user.click(screen.getByRole("checkbox", { name: "Select dev" }));
    server.use(http.delete("*/access/api/v2/users/jan.jansen", () => HttpResponse.json({ errors: [{ status: 409, message: "In use" }] }, { status: 409 })));
    await user.click(screen.getByRole("button", { name: "Delete 2 selected" }));
    dialog = await screen.findByRole("alertdialog", { name: "Delete 2 users?" });
    expect(within(within(dialog).getByRole("list", { name: "Users to delete" })).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "ci-bot",
      "jan.jansen",
    ]);
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Some users were not deleted: jan.jansen: In use");
    expect(screen.getByText("Deleted: ci-bot.")).toBeInTheDocument();
    expect(state.users.map((u) => u.username)).toEqual(["admin", "dev", "jan.jansen"]);
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(await screen.findByRole("button", { name: "Delete 1 selected" })).toBeInTheDocument();
  });

  it("unlocks all users and expires or unexpires every password after confirmation", async () => {
    renderApp("/admin/users");
    await table();
    let user = await chooseMenuItem("All users", "Unlock all users");
    let dialog = await screen.findByRole("alertdialog", { name: "Unlock all users?" });
    await user.click(within(dialog).getByRole("button", { name: "Unlock all users" }));
    expect(await screen.findByText("All users were unlocked.")).toBeInTheDocument();

    user = await chooseMenuItem("All users", "Expire all passwords");
    dialog = await screen.findByRole("alertdialog", { name: "Expire every password?" });
    await user.click(within(dialog).getByRole("button", { name: "Expire all passwords" }));
    expect(await screen.findByText("All passwords have expired.")).toBeInTheDocument();

    user = await chooseMenuItem("All users", "Unexpire all passwords");
    dialog = await screen.findByRole("alertdialog", { name: "Unexpire every password?" });
    await user.click(within(dialog).getByRole("button", { name: "Unexpire all passwords" }));
    expect(await screen.findByText("Expired passwords are valid again.")).toBeInTheDocument();
    expect(state.userCalls).toEqual(["unlockAll", "expireAll", "unexpireAll"]);
  });

  it("shows loading, error with retry, and a note when locked users are unavailable", async () => {
    const user = userEvent.setup();
    let fail = true;
    server.use(
      http.get("*/access/api/v2/users", () => (fail ? HttpResponse.json({ errors: [{ status: 500, message: "Access is down" }] }, { status: 500 }) : undefined)),
      http.get("*/artifactory/api/security/lockedUsers", () => HttpResponse.json({ errors: [{ status: 500, message: "x" }] }, { status: 500 })),
    );
    renderApp("/admin/users");
    expect(await screen.findByText("Loading…")).toBeInTheDocument();
    expect(await screen.findByRole("alert")).toHaveTextContent("Access is down");
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await namesShown()).toHaveLength(5);
    expect(screen.getByRole("note")).toHaveTextContent("locked users are not marked");
  });

  it("shows an empty state with a New user action", async () => {
    state.users = [];
    renderApp("/admin/users");
    expect(await screen.findByText("No users yet")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "New user" })).toHaveLength(2);
  });

  it("is admin-only, and the old Identity & Access link opens it", async () => {
    const { router } = renderApp("/admin/identity?project=alpha");
    expect(await screen.findByRole("heading", { level: 1, name: "Users" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/admin/users");
    expect(router.state.location.search).toBe("?project=alpha");
  });

  it("hides the page from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/admin/users");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: "New user" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/users", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Gebruikers" })).toBeInTheDocument();
    expect(await screen.findByText("Geblokkeerd")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Gebruikers zoeken" })).toBeInTheDocument();
  });
});
