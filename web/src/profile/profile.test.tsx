import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { changePasswordRequest, emptyPasswordDraft, expiryHint, identityTokenRequest, ownTokenRows, passwordProblems } from "./model";

const tokenList = async () => within(await screen.findByRole("region", { name: "Your identity tokens" })).findByRole("table");
const passwordForm = () => screen.getByRole("form", { name: "Change password" });

describe("profile model", () => {
  it("checks the password draft and builds the request", () => {
    expect(passwordProblems(emptyPasswordDraft())).toEqual({ current: "required", next: "required", confirm: "required" });
    expect(passwordProblems({ current: "a", next: "a", confirm: "a" })).toEqual({ next: "same" });
    expect(passwordProblems({ current: "a", next: "b", confirm: "c" })).toEqual({ confirm: "mismatch" });
    expect(passwordProblems({ current: "a", next: "b", confirm: "b" })).toEqual({});
    expect(changePasswordRequest("bob", { current: "a", next: "b", confirm: "b" })).toEqual({
      userName: "bob",
      oldPassword: "a",
      newPassword1: "b",
      newPassword2: "b",
    });
  });

  it("reads the expiration policy", () => {
    expect(expiryHint(undefined)).toEqual({ kind: "unknown" });
    expect(expiryHint({ enabled: true, passwordMaxAge: 30, notifyByEmail: false })).toEqual({ kind: "expires", days: 30, notify: false });
    expect(expiryHint({ enabled: true, passwordMaxAge: 0 })).toEqual({ kind: "none" });
    expect(expiryHint({ enabled: false, passwordMaxAge: 30 })).toEqual({ kind: "none" });
  });

  it("keeps only the user's own tokens, newest first, and builds identity token requests", () => {
    const rows = ownTokenRows(
      [
        { token_id: "a", subject: "x/users/bob", issued_at: 1 },
        { token_id: "b", subject: "x/users/eve", issued_at: 3 },
        { token_id: "c", subject: "bob", issued_at: 2 },
      ],
      "bob",
    );
    expect(rows.map((r) => r.id)).toEqual(["c", "a"]);
    expect(identityTokenRequest("  ")).toEqual({ scope: "applied-permissions/user" });
    expect(identityTokenRequest(" laptop ")).toEqual({ scope: "applied-permissions/user", description: "laptop" });
  });
});

describe("profile page", () => {
  it("shows the account and only the user's own identity tokens", async () => {
    renderApp("/profile");
    expect(await screen.findByRole("heading", { level: 1, name: "Profile" })).toBeInTheDocument();
    expect(screen.getByText("admin@arsenal.local", { selector: "dd" })).toBeInTheDocument();
    expect(screen.getByText("Arsenal Admin")).toBeInTheDocument();
    expect(screen.getByText("Administrator")).toBeInTheDocument();
    const rows = within(await tokenList()).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toHaveTextContent("CI pipeline");
    expect(rows[0]).toHaveTextContent("tok-1");
    expect(await screen.findByText(/Passwords expire after 90 days; you get an e-mail/)).toBeInTheDocument();
  });

  it("checks the password form, shows refusals and changes the password", async () => {
    const user = userEvent.setup();
    renderApp("/profile");
    await screen.findByRole("heading", { level: 1, name: "Profile" });
    await user.click(within(passwordForm()).getByRole("button", { name: "Change password" }));
    expect(screen.getByLabelText("Current password")).toHaveAttribute("aria-invalid", "true");
    expect(state.lastPasswordChange).toBeUndefined();

    await user.type(screen.getByLabelText("Current password"), "wrong");
    await user.type(screen.getByLabelText("New password"), "secret-123");
    await user.type(screen.getByLabelText("Repeat new password"), "secret-124");
    await user.click(within(passwordForm()).getByRole("button", { name: "Change password" }));
    expect(screen.getByText("The passwords do not match.")).toBeInTheDocument();
    await user.clear(screen.getByLabelText("Repeat new password"));
    await user.type(screen.getByLabelText("Repeat new password"), "secret-123");
    await user.click(within(passwordForm()).getByRole("button", { name: "Change password" }));
    expect(await within(passwordForm()).findByRole("alert")).toHaveTextContent("The current password is incorrect");

    await user.clear(screen.getByLabelText("Current password"));
    await user.type(screen.getByLabelText("Current password"), "password");
    await user.click(within(passwordForm()).getByRole("button", { name: "Change password" }));
    expect(await screen.findByText("Your password was changed.")).toBeInTheDocument();
    expect(state.password).toBe("secret-123");
    expect(state.lastPasswordChange).toEqual({ userName: "admin", oldPassword: "password", newPassword1: "secret-123", newPassword2: "secret-123" });
    expect(screen.getByLabelText("Current password")).toHaveValue("");
  });

  it("says when the expiration policy cannot be read", async () => {
    state.passwordExpirationPolicy = null;
    renderApp("/profile");
    expect(await screen.findByText(/expiry policy could not be read/)).toBeInTheDocument();
  });

  it("generates an identity token, shows it once and lists it", async () => {
    const user = userEvent.setup();
    renderApp("/profile");
    await tokenList();
    await user.click(screen.getByRole("button", { name: "Generate an identity token" }));
    const dialog = await screen.findByRole("dialog", { name: "Generate an identity token" });
    await user.type(within(dialog).getByLabelText("Description (optional)"), "laptop");
    await user.click(within(dialog).getByRole("button", { name: "Generate" }));
    expect(await within(dialog).findByLabelText("Access token")).toHaveValue("mock-token");
    expect(within(dialog).getByText(/Valid for 1 year/)).toBeInTheDocument();
    expect(state.lastTokenRequest).toEqual({ scope: "applied-permissions/user", description: "laptop" });
    await user.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(async () => expect(within(await tokenList()).getAllByRole("row")).toHaveLength(3));
  });

  it("opens the generate dialog from ?generate=1 and shows refusals", async () => {
    server.use(http.post("*/access/api/v1/tokens", () => HttpResponse.json({ message: "Token limit reached" }, { status: 400 })));
    const user = userEvent.setup();
    const { router } = renderApp("/profile?generate=1");
    const dialog = await screen.findByRole("dialog", { name: "Generate an identity token" });
    await user.click(within(dialog).getByRole("button", { name: "Generate" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Token limit reached");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(router.state.location.search).toBe(""));
  });

  it("revokes an own token after confirmation and shows the empty state", async () => {
    const user = userEvent.setup();
    renderApp("/profile");
    await user.click(await screen.findByRole("button", { name: "Revoke token tok-1" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Revoke token CI pipeline?" });
    await user.click(within(dialog).getByRole("button", { name: "Revoke" }));
    expect(await screen.findByText("Revoked tok-1.")).toBeInTheDocument();
    expect(await screen.findByText("No identity tokens")).toBeInTheDocument();
    expect(state.tokens.map((t) => t.token_id)).not.toContain("tok-1");
  });

  it("shows a token list error with retry", async () => {
    let fail = true;
    server.use(
      http.get("*/access/api/v1/tokens", ({ request }) =>
        fail && new URL(request.url).searchParams.get("subject") === "me" ? HttpResponse.json({ message: "Tokens unavailable" }, { status: 500 }) : undefined,
      ),
    );
    const user = userEvent.setup();
    renderApp("/profile");
    expect(await screen.findByText("Tokens unavailable")).toBeInTheDocument();
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await tokenList()).toBeInTheDocument();
  });

  it("works for non-admins without admin badges", async () => {
    state.isAdmin = false;
    renderApp("/profile");
    expect(await screen.findByText("dev@arsenal.local")).toBeInTheDocument();
    expect(screen.queryByText("Administrator")).not.toBeInTheDocument();
    const rows = within(await tokenList()).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toHaveTextContent("Old laptop");
    expect(rows[0]).toHaveTextContent("Expired");
  });

  it("speaks Dutch", async () => {
    renderApp("/profile", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Profiel" })).toBeInTheDocument();
    expect(await screen.findByRole("region", { name: "Je identiteitstokens" })).toBeInTheDocument();
  });
});
