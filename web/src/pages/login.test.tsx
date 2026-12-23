import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { afterEach, describe, expect, it, vi } from "vitest";
import { resetMockState, sessionHint, state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { expiresAt } from "../session/session";
import { renderApp } from "../test/render";
import { mockSignInPage } from "../mocks/workspace";
import { leave, REMEMBER_KEY } from "./LoginPage";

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

  it("names the Indentia Platform and links to it", async () => {
    resetMockState(false);
    renderApp("/login");
    const credit = await screen.findByRole("link", { name: "Part of Indentia Platform" });
    expect(credit).toHaveAttribute("href", "https://indentia.ai");
    expect(credit).toHaveClass("ar-credit");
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

describe("sign-in page modes", () => {
  const zitadel = { id: "0b6f2c1e-0a9d-4e8b-9a51-3c2d1e0f9a7b", name: "ZITADEL" };
  const keycloak = { id: "7d1c3b2a-5e4f-4a6b-8c9d-0e1f2a3b4c5d", name: "Keycloak" };
  const ssoUrl = (id: string) => `/api/v1/auth/sso/oidc/${id}/login`;
  afterEach(() => vi.restoreAllMocks());

  it("shows only the SSO button in sso mode", async () => {
    resetMockState(false);
    mockSignInPage({ mode: "sso", sso_provider: null }, [zitadel]);
    renderApp("/login");
    expect(await screen.findByRole("button", { name: "Sign in with ZITADEL" })).toBeInTheDocument();
    expect(screen.getByText("Sign in with your organization account.")).toBeInTheDocument();
    expect(screen.queryByLabelText("Username")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
  });

  it("goes straight to the only provider in sso_redirect mode", async () => {
    resetMockState(false);
    const to = vi.spyOn(leave, "to").mockImplementation(() => {});
    mockSignInPage({ mode: "sso_redirect", sso_provider: null }, [zitadel]);
    renderApp("/login?next=/packages");
    expect(await screen.findByText("Taking you to ZITADEL…")).toBeInTheDocument();
    await waitFor(() => expect(to).toHaveBeenCalledTimes(1));
    expect(to.mock.calls[0][0]).toBe(ssoUrl(zitadel.id));
    expect(sessionStorage.getItem("arsenal.sso.next")).toBe("/packages");
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
  });

  it("uses the configured provider when several are enabled, and the buttons when none is", async () => {
    resetMockState(false);
    const to = vi.spyOn(leave, "to").mockImplementation(() => {});
    mockSignInPage({ mode: "sso_redirect", sso_provider: keycloak.id }, [zitadel, keycloak]);
    const first = renderApp("/login");
    await waitFor(() => expect(to).toHaveBeenCalledWith(ssoUrl(keycloak.id)));
    first.unmount();

    to.mockClear();
    mockSignInPage({ mode: "sso_redirect", sso_provider: null });
    renderApp("/login");
    expect(await screen.findByRole("button", { name: "Sign in with ZITADEL" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in with Keycloak" })).toBeInTheDocument();
    expect(to).not.toHaveBeenCalled();
  });

  it("shows the full page with ?local, whatever the mode", async () => {
    resetMockState(false);
    const to = vi.spyOn(leave, "to").mockImplementation(() => {});
    mockSignInPage({ mode: "sso_redirect", sso_provider: null }, [zitadel]);
    renderApp("/login?local");
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Sign in with ZITADEL" })).toBeInTheDocument();
    expect(to).not.toHaveBeenCalled();
  });

  it("does not sign a user straight back in after signing out", async () => {
    resetMockState(false);
    const to = vi.spyOn(leave, "to").mockImplementation(() => {});
    mockSignInPage({ mode: "sso_redirect", sso_provider: null }, [zitadel]);
    renderApp("/login?signed_out=1");
    expect(await screen.findByText("You are signed out.")).toBeInTheDocument();
    await userEvent.setup().click(screen.getByRole("button", { name: "Sign in with ZITADEL" }));
    expect(to).toHaveBeenCalledWith(ssoUrl(zitadel.id));
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
  });

  it("falls back to the form while no SSO provider is enabled", async () => {
    resetMockState(false);
    const to = vi.spyOn(leave, "to").mockImplementation(() => {});
    mockSignInPage({ mode: "sso_redirect", sso_provider: null });
    renderApp("/login");
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
    expect(to).not.toHaveBeenCalled();
  });

  it("falls back to the form when the setting cannot be read", async () => {
    resetMockState(false);
    mockSignInPage({ mode: "sso", sso_provider: null }, [zitadel]);
    server.use(http.get("*/api/v1/system/config", () => HttpResponse.json({}, { status: 500 })));
    renderApp("/login");
    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Sign in with ZITADEL" })).toBeInTheDocument();
  });
});
