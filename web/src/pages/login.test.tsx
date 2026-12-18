import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { resetMockState, sessionHint, state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { expiresAt } from "../session/session";
import { renderApp } from "../test/render";
import { REMEMBER_KEY } from "./LoginPage";

async function signIn(username = "admin", password = "password") {
  const user = userEvent.setup();
  const name = await screen.findByLabelText("Username");
  await user.clear(name);
  await user.type(name, username);
  await user.type(screen.getByLabelText("Password"), password);
  await user.click(screen.getByRole("button", { name: "Sign in" }));
  return user;
}

describe("login", () => {
  it("shows only the logo and a spinner while the session is checked", async () => {
    resetMockState(false);
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    server.use(
      http.get("*/api/v1/auth/me", async () => {
        await gate;
        return HttpResponse.json({ message: "Unauthorized" }, { status: 401 });
      }),
    );
    renderApp("/login");
    expect(await screen.findByRole("status", { name: "Checking your session" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Username")).not.toBeInTheDocument();
    release();
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
  });

  it("redirects a signed-out visitor to /login?next= and back after sign-in", async () => {
    resetMockState(false);
    const { router } = renderApp("/artifacts?class=remote");
    await waitFor(() => expect(router.state.location.pathname).toBe("/login"));
    expect(router.state.location.search).toBe("?next=%2Fartifacts%3Fclass%3Dremote");
    await signIn();
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts"));
    expect(router.state.location.search).toBe("?class=remote");
    expect(expiresAt()).not.toBeNull();
  });

  it("ignores an off-site next", async () => {
    resetMockState(false);
    const { router } = renderApp("/login?next=//evil.example/x");
    await signIn();
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
  });

  it("sends a visitor who is already signed in straight on", async () => {
    const { router } = renderApp("/login?next=%2Fadmin%2Ftokens");
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/tokens"));
  });

  it("renews the session from the refresh cookie instead of asking to sign in", async () => {
    resetMockState(false, true);
    const { router } = renderApp("/admin/tokens");
    expect(await screen.findByRole("heading", { name: "Access tokens" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/admin/tokens");
  });

  it("shows the server message on failed sign-in", async () => {
    resetMockState(false);
    renderApp("/login");
    await signIn("admin", "wrong");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Could not sign in");
    expect(alert).toHaveTextContent("Sign-in failed: Invalid credentials");
  });

  it("keeps the button disabled until both fields are filled", async () => {
    resetMockState(false);
    renderApp("/login");
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Username"), "admin");
    expect(screen.getByRole("button", { name: "Sign in" })).toBeDisabled();
  });

  it("asks a second-factor account for its code and finishes the sign-in", async () => {
    resetMockState(false);
    let verified: unknown = null;
    server.use(
      http.post("*/api/v1/auth/login", () =>
        HttpResponse.json({ access_token: "", refresh_token: "", expires_in: 0, token_type: "Bearer", must_change_password: false, totp_required: true, totp_token: "t" }),
      ),
      http.post("*/api/v1/auth/totp/verify", async ({ request }) => {
        verified = await request.json();
        state.signedIn = true;
        sessionHint(true);
        return HttpResponse.json({ access_token: "a", refresh_token: "r", expires_in: 900, token_type: "Bearer", must_change_password: false });
      }),
    );
    const { router } = renderApp("/login?next=/artifacts");
    const user = await signIn();
    expect(await screen.findByText("Second factor required")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/login");
    await user.type(screen.getByLabelText("Authentication code"), "123456");
    await user.click(screen.getByRole("button", { name: "Verify" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts"));
    expect(verified).toEqual({ totp_token: "t", code: "123456" });
  });

  it("makes a first sign-in choose a new password before it continues", async () => {
    resetMockState(false);
    const logins: unknown[] = [];
    let changed: unknown = null;
    server.use(
      http.post("*/api/v1/auth/login", async ({ request }) => {
        const body = (await request.json()) as { password: string };
        logins.push(body);
        const first = body.password === "generated";
        if (!first) {
          state.signedIn = true;
          sessionHint(true);
        }
        return HttpResponse.json({ access_token: "a", refresh_token: "r", expires_in: 900, token_type: "Bearer", must_change_password: first });
      }),
      http.post("*/api/v1/users/me/password", async ({ request }) => {
        changed = await request.json();
        return new HttpResponse(null, { status: 200 });
      }),
    );
    const { router } = renderApp("/login?next=/artifacts");
    const user = await signIn("admin", "generated");
    expect(await screen.findByText("Choose a new password")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/login");

    await user.type(screen.getByLabelText("New password"), "generated");
    await user.type(screen.getByLabelText("Repeat new password"), "generated");
    expect(screen.getByRole("alert")).toHaveTextContent("The new password must differ from the current one.");
    expect(screen.getByRole("button", { name: "Save and continue" })).toBeDisabled();

    await user.clear(screen.getByLabelText("New password"));
    await user.clear(screen.getByLabelText("Repeat new password"));
    await user.type(screen.getByLabelText("New password"), "Fresh-pass-2026");
    await user.type(screen.getByLabelText("Repeat new password"), "Fresh-pass-2027");
    expect(screen.getByRole("alert")).toHaveTextContent("The passwords do not match.");

    await user.clear(screen.getByLabelText("Repeat new password"));
    await user.type(screen.getByLabelText("Repeat new password"), "Fresh-pass-2026");
    await user.click(screen.getByRole("button", { name: "Save and continue" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts"));
    expect(changed).toEqual({ current_password: "generated", new_password: "Fresh-pass-2026" });
    expect(logins).toEqual([
      { username: "admin", password: "generated" },
      { username: "admin", password: "Fresh-pass-2026" },
    ]);
  });

  it("keeps the new-password form and says why when the change is refused", async () => {
    resetMockState(false);
    server.use(
      http.post("*/api/v1/auth/login", () =>
        HttpResponse.json({ access_token: "a", refresh_token: "r", expires_in: 900, token_type: "Bearer", must_change_password: true }),
      ),
      http.post("*/api/v1/users/me/password", () =>
        HttpResponse.json({ code: "VALIDATION_ERROR", message: "Password is too short" }, { status: 422 }),
      ),
    );
    const { router } = renderApp("/login");
    const user = await signIn("admin", "generated");
    await user.type(await screen.findByLabelText("New password"), "short");
    await user.type(screen.getByLabelText("Repeat new password"), "short");
    await user.click(screen.getByRole("button", { name: "Save and continue" }));
    expect(await screen.findByText(/The password was not changed: .*too short/)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/login");
  });

  it("remembers the username when asked, and forgets it when not", async () => {
    resetMockState(false);
    renderApp("/login");
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Username"), "admin");
    await user.type(screen.getByLabelText("Password"), "password");
    await user.click(screen.getByRole("checkbox", { name: "Remember me" }));
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(localStorage.getItem(REMEMBER_KEY)).toBe("admin"));
  });

  it("forgets a remembered username when the box is cleared", async () => {
    resetMockState(false);
    localStorage.setItem(REMEMBER_KEY, "admin");
    const { router } = renderApp("/login");
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText("Password"), "password");
    await user.click(screen.getByRole("checkbox", { name: "Remember me" }));
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(localStorage.getItem(REMEMBER_KEY)).toBeNull();
  });

  it("prefills a remembered username and focuses the password", async () => {
    resetMockState(false);
    localStorage.setItem(REMEMBER_KEY, "admin");
    renderApp("/login");
    expect(await screen.findByLabelText("Username")).toHaveValue("admin");
    expect(screen.getByRole("checkbox", { name: "Remember me" })).toBeChecked();
    expect(screen.getByLabelText("Password")).toHaveFocus();
    await signIn("admin", "password");
    await waitFor(() => expect(state.signedIn).toBe(true));
  });

  it("is fully keyboard operable", async () => {
    resetMockState(false);
    const { router } = renderApp("/login");
    const user = userEvent.setup();
    await screen.findByLabelText("Username");
    await user.keyboard("admin");
    await user.tab();
    await user.keyboard("password");
    await user.tab();
    expect(screen.getByRole("checkbox", { name: "Remember me" })).toHaveFocus();
    await user.tab();
    expect(screen.getByRole("button", { name: "Sign in" })).toHaveFocus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
  });

  it("shows the service-unavailable overlay when the ping fails, and retries", async () => {
    resetMockState(false);
    let up = false;
    server.use(
      http.get("*/artifactory/api/system/ping", () =>
        up ? HttpResponse.text("OK") : new HttpResponse("down", { status: 503 }),
      ),
    );
    renderApp("/login");
    const dialog = await screen.findByRole("alertdialog", { name: "Arsenal is unavailable" });
    up = true;
    await userEvent.setup().click(dialog.querySelector("button")!);
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  });

  it("renders in Dutch", async () => {
    resetMockState(false);
    renderApp("/login", "nl");
    expect(await screen.findByRole("heading", { name: "Inloggen bij Arsenal" })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Onthoud mij" })).toBeInTheDocument();
  });
});

describe("session", () => {
  it("sends the user to /login?next= when a call fails and the session cannot be renewed", async () => {
    const { router, client } = renderApp("/admin/tokens?sort=id");
    await screen.findByText("tok-1");
    resetMockState(false, false);
    server.use(http.get("*/access/api/v1/tokens", () => HttpResponse.json({}, { status: 401 })));
    await client.invalidateQueries({ queryKey: ["access", "tokens"] });
    await waitFor(() => expect(router.state.location.pathname).toBe("/login"));
    expect(router.state.location.search).toBe("?next=%2Fadmin%2Ftokens%3Fsort%3Did");
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
  });

  it("signs out through /logout", async () => {
    resetMockState(true, true);
    sessionStorage.setItem("arsenal.session.expiresAt", String(Date.now() + 60_000));
    const { router } = renderApp("/logout");
    await waitFor(() => expect(router.state.location.pathname).toBe("/login"));
    expect(state.signedIn).toBe(false);
    expect(expiresAt()).toBeNull();
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
  });
});

describe("login through the Indentia gateway", () => {
  it("signs in with the gateway account without showing the form", async () => {
    resetMockState(false);
    state.gate = true;
    const { router } = renderApp("/artifacts?class=remote");
    await waitFor(() => expect(expiresAt()).not.toBeNull());
    expect(state.signedIn).toBe(true);
    await waitFor(() => expect(router.state.location.pathname).toBe("/artifacts"));
    expect(router.state.location.search).toBe("?class=remote");
    expect(screen.queryByLabelText("Username")).not.toBeInTheDocument();
  });

  it("shows only the form when there is no gateway", async () => {
    resetMockState(false);
    renderApp("/login");
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Sign in with your organization" })).not.toBeInTheDocument();
  });

  it("waits for the button after signing out", async () => {
    resetMockState(false);
    state.gate = true;
    const { router } = renderApp("/login?signed_out=1");
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
    expect(state.signedIn).toBe(false);
    await userEvent.setup().click(screen.getByRole("button", { name: "Sign in with your organization" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
  });

  it("signing out lands on the form, not straight back in", async () => {
    resetMockState(true);
    state.gate = true;
    const { router } = renderApp("/logout");
    await waitFor(() => expect(router.state.location.pathname).toBe("/login"));
    expect(router.state.location.search).toBe("?signed_out=1");
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
    expect(state.signedIn).toBe(false);
  });

  it("sends a gateway account with a second factor to the code form", async () => {
    resetMockState(false);
    let verified: unknown = null;
    server.use(
      http.post("*/api/v1/auth/sso/gate", () =>
        HttpResponse.json({ access_token: "", refresh_token: "", expires_in: 0, token_type: "Bearer", must_change_password: false, totp_required: true, totp_token: "gate-pending" }),
      ),
      http.post("*/api/v1/auth/totp/verify", async ({ request }) => {
        verified = await request.json();
        state.signedIn = true;
        sessionHint(true);
        return HttpResponse.json({ access_token: "a", refresh_token: "r", expires_in: 900, token_type: "Bearer", must_change_password: false });
      }),
    );
    const { router } = renderApp("/login");
    const code = await screen.findByLabelText("Authentication code");
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
    const user = userEvent.setup();
    await user.type(code, "654321");
    await user.click(screen.getByRole("button", { name: "Verify" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(verified).toEqual({ totp_token: "gate-pending", code: "654321" });
  });

  it("keeps the form and says why when the gateway refuses", async () => {
    resetMockState(false);
    server.use(
      http.post("*/api/v1/auth/sso/gate", () =>
        HttpResponse.json({ code: "UNAUTHORIZED", message: "No gateway identity on this request" }, { status: 401 }),
      ),
    );
    renderApp("/login");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Signing in with your organization account did not work: No gateway identity on this request");
    expect(screen.getByLabelText("Username")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in with your organization" })).toBeInTheDocument();
  });
});
