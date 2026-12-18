import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { buildTokenRows, durationParts, emptyTokenDraft, matchesToken, parseScope, subjectName, tokenProblems, tokenRequest } from "./model";

const table = async () => within(await screen.findByRole("region", { name: "Access tokens" })).findByRole("table");
const idsShown = async () =>
  within(await table())
    .getAllByRole("row")
    .slice(1)
    .map((r) => /tok-\d+/.exec(r.textContent ?? "")?.[0]);
const rowOf = async (id: string) => (await within(await table()).findByText(id)).closest("tr") as HTMLElement;

describe("token model", () => {
  it("reads scopes and subjects", () => {
    expect(parseScope("applied-permissions/user").kind).toBe("user");
    expect(parseScope(undefined).kind).toBe("user");
    expect(parseScope("applied-permissions/admin").kind).toBe("admin");
    expect(parseScope('applied-permissions/groups:"a",b')).toMatchObject({ kind: "groups", groups: ["a", "b"] });
    expect(parseScope("openid applied-permissions/roles:alpha:dev:ops")).toMatchObject({ kind: "role", project: "alpha", role: "dev:ops" });
    expect(parseScope("system:metrics:r").kind).toBe("other");
    expect(parseScope("applied-permissions/other").kind).toBe("other");
    expect(subjectName("svc@01/users/ci-bot")).toBe("ci-bot");
    expect(subjectName("admin")).toBe("admin");
  });

  it("builds rows and matches them partially", () => {
    const [row] = buildTokenRows([{ token_id: "t1", subject: "x/users/bob", scope: "applied-permissions/roles:p1:r", last_used: 5 }]);
    expect(row).toMatchObject({ id: "t1", name: "bob", project: "p1", description: "", lastUsed: 5, refreshable: false });
    expect(matchesToken(row, " P1 ")).toBe(true);
    expect(matchesToken(row, "bob")).toBe(true);
    expect(matchesToken(row, "zzz")).toBe(false);
    expect(matchesToken(row, "")).toBe(true);
  });

  it("checks drafts and builds the request", () => {
    expect(tokenProblems(emptyTokenDraft())).toEqual({ username: "required" });
    expect(tokenProblems({ ...emptyTokenDraft(), kind: "admin", username: "a b" })).toEqual({ username: "invalid" });
    expect(tokenProblems({ ...emptyTokenDraft(), kind: "groups" })).toEqual({ groups: "required" });
    expect(tokenProblems({ ...emptyTokenDraft(), kind: "groups", groups: "a, b/c" })).toEqual({ groups: "invalid" });
    expect(tokenProblems({ ...emptyTokenDraft(), kind: "role", project: "p:q" })).toEqual({ project: "invalid", role: "required" });
    expect(tokenProblems({ ...emptyTokenDraft(), kind: "role" })).toEqual({ project: "required", role: "required" });

    expect(tokenRequest({ ...emptyTokenDraft(), username: " bob " })).toEqual({ scope: "applied-permissions/user", username: "bob" });
    expect(
      tokenRequest({
        ...emptyTokenDraft(),
        kind: "role",
        project: "alpha",
        role: "dev",
        description: " d ",
        expiry: "86400",
        refreshable: true,
        service: "all",
      }),
    ).toEqual({
      scope: "applied-permissions/roles:alpha:dev",
      project_key: "alpha",
      description: "d",
      expires_in: 86400,
      refreshable: true,
      audience: "*@*",
    });
    expect(tokenRequest({ ...emptyTokenDraft(), kind: "groups", groups: "a, ,b", expiry: "never", audience: "x@y" })).toEqual({
      scope: "applied-permissions/groups:a,b",
      expires_in: 0,
      audience: "x@y",
    });
    expect(tokenRequest({ ...emptyTokenDraft(), kind: "admin", username: "root" }).scope).toBe("applied-permissions/admin");
  });

  it("names durations by their largest whole unit", () => {
    expect(durationParts(31_536_000)).toEqual([1, "years"]);
    expect(durationParts(7200)).toEqual([2, "hours"]);
    expect(durationParts(90_000)).toEqual([25, "hours"]);
    expect(durationParts(90_061)).toEqual([1, "days"]);
    expect(durationParts(120)).toEqual([2, "minutes"]);
    expect(durationParts(5)).toEqual([5, "seconds"]);
  });
});

describe("access tokens page", () => {
  it("lists tokens with scope, project role, expiry and last use; sorts and searches", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/tokens");
    expect(await screen.findByRole("heading", { level: 1, name: "Access tokens" })).toBeInTheDocument();
    expect(await idsShown()).toEqual(["tok-1", "tok-2", "tok-3", "tok-4"]);
    const groupRow = await rowOf("tok-2");
    expect(within(groupRow).getByText("ci-bot")).toBeInTheDocument();
    expect(within(groupRow).getByText("Groups")).toBeInTheDocument();
    expect(within(groupRow).getByText("deployers, readers")).toBeInTheDocument();
    expect(within(await rowOf("tok-3")).getByText("alpha")).toBeInTheDocument();
    expect(within(await rowOf("tok-3")).getByText("· developer")).toBeInTheDocument();
    expect(within(await rowOf("tok-3")).getByText("Never")).toBeInTheDocument();
    expect(within(await rowOf("tok-4")).getByText("Expired")).toBeInTheDocument();
    expect(within(await rowOf("tok-1")).getByText("Not recorded")).toBeInTheDocument();
    expect(screen.getByText("4 tokens")).toBeInTheDocument();

    await user.click(within(await table()).getByRole("button", { name: "Sort subject" }));
    expect(await idsShown()).toEqual(["tok-1", "tok-3", "tok-2", "tok-4"]);

    await user.type(screen.getByRole("textbox", { name: "Search tokens" }), "ALPHA");
    expect(await idsShown()).toEqual(["tok-3"]);
    expect(router.state.location.search).toBe("?q=ALPHA");
    expect(screen.getByText("1 of 4 tokens")).toBeInTheDocument();
    await user.clear(screen.getByRole("textbox", { name: "Search tokens" }));
    await user.type(screen.getByRole("textbox", { name: "Search tokens" }), "nothing");
    expect(await screen.findByText("No matching tokens")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(await idsShown()).toHaveLength(4);
  });

  it("revokes one token after confirmation", async () => {
    const user = userEvent.setup();
    renderApp("/admin/tokens");
    await user.click(await screen.findByRole("button", { name: "Revoke token tok-2" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Revoke token tok-2?" });
    await user.click(within(dialog).getByRole("button", { name: "Revoke" }));
    expect(await screen.findByText("Revoked tok-2.")).toBeInTheDocument();
    await waitFor(async () => expect(await idsShown()).toEqual(["tok-1", "tok-3", "tok-4"]));
    expect(state.tokens.map((t) => t.token_id)).not.toContain("tok-2");
  });

  it("revokes several tokens and reports the ones refused", async () => {
    state.tokens.push({ token_id: "tok-locked", subject: "ops" });
    const user = userEvent.setup();
    renderApp("/admin/tokens");
    await user.click(await screen.findByRole("checkbox", { name: "Select token tok-4" }));
    await user.click(screen.getByRole("checkbox", { name: "Select token tok-locked" }));
    await user.click(screen.getByRole("button", { name: "Revoke selected (2)" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Revoke 2 tokens?" });
    expect(within(within(dialog).getByRole("list", { name: "Tokens to revoke" })).getAllByRole("listitem")).toHaveLength(2);
    await user.click(within(dialog).getByRole("button", { name: "Revoke" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("tok-locked: This token cannot be revoked");
    expect(screen.getByText("Revoked tok-4.")).toBeInTheDocument();
    // The refused token stays selected; the revoked one is gone from the list.
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(await screen.findByRole("button", { name: "Revoke selected (1)" })).toBeInTheDocument();
    expect(state.tokens.map((t) => t.token_id)).not.toContain("tok-4");
  });

  it("selects every shown token from the header", async () => {
    const user = userEvent.setup();
    renderApp("/admin/tokens?q=alpha");
    await user.click(await screen.findByRole("checkbox", { name: "Select all shown tokens" }));
    expect(screen.getByRole("button", { name: "Revoke selected (1)" })).toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: "Select all shown tokens" }));
    expect(screen.queryByRole("button", { name: /Revoke selected/ })).not.toBeInTheDocument();
  });

  it("revokes a token by its value, and shows a refusal", async () => {
    const user = userEvent.setup();
    renderApp("/admin/tokens");
    await user.click(await screen.findByRole("button", { name: "Revoke by value" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Revoke a token by its value" });
    const confirm = within(dialog).getByRole("button", { name: "Revoke" });
    expect(confirm).toBeDisabled();
    await user.type(within(dialog).getByRole("textbox", { name: "Token value" }), "wrong");
    await user.click(confirm);
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Token not found");
    await user.clear(within(dialog).getByRole("textbox", { name: "Token value" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Token value" }), "value-tok-3");
    await user.click(confirm);
    expect(await screen.findByText("The token was revoked.")).toBeInTheDocument();
    expect(state.tokens.map((t) => t.token_id)).not.toContain("tok-3");
  });

  it("generates a project role token and shows it once with copy", async () => {
    const user = userEvent.setup();
    renderApp("/admin/tokens");
    await user.click(await screen.findByRole("button", { name: "Generate token" }));
    const dialog = await screen.findByRole("dialog", { name: "Generate token" });
    expect(await within(dialog).findByRole("option", { name: "Server default (1 year)" })).toBeInTheDocument();
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Token scope" }), "role");
    await user.click(within(dialog).getByRole("button", { name: "Generate" }));
    expect(within(dialog).getByText("Enter the project key.")).toBeInTheDocument();
    expect(within(dialog).getByText("Enter the role.")).toBeInTheDocument();
    expect(state.lastTokenRequest).toBeUndefined();

    await user.type(within(dialog).getByRole("textbox", { name: "Description" }), "Alpha CI");
    await user.type(within(dialog).getByRole("textbox", { name: "Project key" }), "alpha");
    await user.type(within(dialog).getByRole("textbox", { name: "Project role" }), "developer");
    await user.type(within(dialog).getByRole("textbox", { name: "User name (optional)" }), "alpha-ci");
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Service" }), "all");
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Expires in" }), "604800");
    await user.click(within(dialog).getByRole("switch", { name: "Refreshable" }));
    await user.click(within(dialog).getByRole("button", { name: "Generate" }));

    expect(await within(dialog).findByText("Copy the token now: it is shown only once.")).toBeInTheDocument();
    expect(state.lastTokenRequest).toEqual({
      scope: "applied-permissions/roles:alpha:developer",
      project_key: "alpha",
      username: "alpha-ci",
      description: "Alpha CI",
      expires_in: 604800,
      refreshable: true,
      audience: "*@*",
    });
    expect(within(dialog).getByText("Valid for 7 days.")).toBeInTheDocument();
    expect(within(dialog).getByRole("textbox", { name: "Access token" })).toHaveValue("mock-token-tok-5");
    expect(within(dialog).getByRole("textbox", { name: "Refresh token" })).toHaveValue("mock-refresh-tok-5");

    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await user.click(within(dialog).getByRole("button", { name: "Copy Access token" }));
    expect(writeText).toHaveBeenCalledWith("mock-token-tok-5");
    expect(await within(dialog).findByText("Copied")).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Done" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(await within(await table()).findByText("tok-5")).toBeInTheDocument();
    expect(screen.getByText("Token tok-5 was generated.")).toBeInTheDocument();
  });

  it("generates a never-expiring admin token, and shows a refusal", async () => {
    const user = userEvent.setup();
    renderApp("/admin/tokens");
    await user.click(await screen.findByRole("button", { name: "Generate token" }));
    const dialog = await screen.findByRole("dialog", { name: "Generate token" });
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Token scope" }), "admin");
    await user.type(within(dialog).getByRole("textbox", { name: "User name" }), "ghost");
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Expires in" }), "never");
    await user.click(within(dialog).getByRole("button", { name: "Generate" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("User 'ghost' does not exist");

    await user.clear(within(dialog).getByRole("textbox", { name: "User name" }));
    await user.type(within(dialog).getByRole("textbox", { name: "User name" }), "admin");
    await user.click(within(dialog).getByRole("button", { name: "Generate" }));
    expect(await within(dialog).findByText("It does not expire.")).toBeInTheDocument();
    expect(state.lastTokenRequest).toEqual({ scope: "applied-permissions/admin", username: "admin", expires_in: 0 });
  });

  it("still generates when the default expiry cannot be read", async () => {
    state.tokenDefaultExpiry = null;
    const user = userEvent.setup();
    renderApp("/admin/tokens");
    await user.click(await screen.findByRole("button", { name: "Generate token" }));
    const dialog = await screen.findByRole("dialog", { name: "Generate token" });
    expect(await within(dialog).findByText("The server default could not be read; it still applies.")).toBeInTheDocument();
    expect(within(dialog).getByRole("option", { name: "Server default" })).toBeInTheDocument();
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Token scope" }), "groups");
    await user.type(within(dialog).getByRole("textbox", { name: "Groups" }), "deployers");
    await user.click(within(dialog).getByRole("button", { name: "Generate" }));
    expect(await within(dialog).findByText("Valid for 1 hour.")).toBeInTheDocument();
    expect(state.lastTokenRequest).toEqual({ scope: "applied-permissions/groups:deployers" });
  });

  it("shows loading, empty and error-with-retry states", async () => {
    state.tokens = [];
    const user = userEvent.setup();
    renderApp("/admin/tokens");
    expect(screen.getByText("Loading…")).toBeInTheDocument();
    expect(await screen.findByText("No access tokens")).toBeInTheDocument();
    // The empty state offers Generate token next to the one in the heading.
    const buttons = screen.getAllByRole("button", { name: "Generate token" });
    expect(buttons).toHaveLength(2);
    await user.click(buttons[1]);
    expect(await screen.findByRole("dialog", { name: "Generate token" })).toBeInTheDocument();
  });

  it("shows an error with retry when the list fails", async () => {
    let fail = true;
    server.use(
      http.get("*/access/api/v1/tokens", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Token store down" }] }, { status: 500 }) : HttpResponse.json({ tokens: [] }),
      ),
    );
    const user = userEvent.setup();
    renderApp("/admin/tokens");
    expect(await screen.findByText(/Token store down/)).toBeInTheDocument();
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No access tokens")).toBeInTheDocument();
  });

  it("sends admins from /tokens to the administration page, keeping the query", async () => {
    const { router } = renderApp("/tokens?q=ci");
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/tokens"));
    expect(router.state.location.search).toBe("?q=ci");
    expect(await screen.findByRole("link", { name: "Access tokens" })).toBeInTheDocument();
  });

  it("shows non-admins their own tokens without admin actions, and guards /admin/tokens", async () => {
    state.isAdmin = false;
    const user = userEvent.setup();
    const { unmount } = renderApp("/tokens");
    expect(await idsShown()).toEqual(["tok-4"]);
    expect(screen.getByText("Your access tokens. Revoke one you no longer use.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Generate token" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Revoke by value" })).not.toBeInTheDocument();
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Revoke token tok-4" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Revoke" }));
    expect(await screen.findByText("You have no stored tokens.")).toBeInTheDocument();
    unmount();

    renderApp("/admin/tokens");
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Access tokens" })).not.toBeInTheDocument();
  });

  it("renders Dutch strings", async () => {
    renderApp("/admin/tokens", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Toegangstokens" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Token maken" })).toBeInTheDocument();
    expect(screen.getByText("Projectrol")).toBeInTheDocument();
  });
});
