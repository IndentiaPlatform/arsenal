import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, it, expect, vi } from "vitest";
import { http, HttpResponse } from "msw";
import { renderApp } from "../test/render";
import { resetMockState, state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { mockSignInPage } from "../mocks/workspace";
import { validIssuer } from "./ProvidersPage";
import { identity } from "../api/identity";
import { auth } from "../api";
import { safeNext } from "../session/next";

const button = (name: string) => screen.findByRole("button", { name });
afterEach(() => {
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
  sessionStorage.clear();
});

describe("OIDC administration", () => {
  it("selects ZITADEL or a Keycloak realm, edits without leaking the secret, enables and removes a provider", async () => {
    const user = userEvent.setup();
    const { client } = renderApp("/admin/oidc");
    await screen.findByText("No providers configured");
    await user.click(await button("Add provider"));
    const templates = await screen.findByLabelText("Template");
    await user.selectOptions(templates, "zitadel");
    expect(screen.getByLabelText("Issuer URL")).toHaveValue("https://auth.indentia.ai");
    await user.selectOptions(templates, "keycloak");
    expect(screen.getByLabelText("Issuer URL")).toHaveValue("");
    await user.type(screen.getByLabelText("Issuer URL"), "https://id.example.org/realms/dev");
    await user.type(screen.getByLabelText("Display name"), "Keycloak Dev");
    await user.type(screen.getByLabelText("Client ID"), "registry");
    const dummy = crypto.randomUUID();
    await user.type(screen.getByLabelText("Client secret"), dummy);
    await user.click(await button("Save"));
    await screen.findByText("Keycloak Dev");
    expect(await auth.ssoProviders()).toEqual([]);
    expect(await identity.list()).toMatchObject([
      {
        name: "Keycloak Dev",
        scopes: ["openid", "profile", "email"],
        pkce_enabled: true,
        is_enabled: false,
        has_secret: true,
        auto_create_users: false,
      },
    ]);
    expect(
      JSON.stringify(
        client
          .getQueryCache()
          .getAll()
          .map((q) => q.state.data),
      ),
    ).not.toContain(dummy);
    const spy = vi.spyOn(identity, "update");
    await user.click(await button("Edit provider"));
    expect(await screen.findByLabelText("Client secret")).toHaveValue("");
    await user.click(screen.getByLabelText("Create users on first sign-in"));
    await user.click(await button("Save"));
    await waitFor(() => expect(spy).toHaveBeenCalledTimes(1));
    expect(spy.mock.calls[0][1]).not.toHaveProperty("client_secret");
    await user.click(await button("Enable"));
    await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Enable" }));
    await screen.findByText("Enabled");
    expect(await auth.ssoProviders()).toMatchObject([{ name: "Keycloak Dev", provider_type: "oidc" }]);
    await user.click(await button("Delete"));
    await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete" }));
    await screen.findByText("No providers configured");
    expect(await auth.ssoProviders()).toEqual([]);
  });
  it("forces PKCE for a public client and provisions a provider-scoped group", async () => {
    const user = userEvent.setup();
    const provision = vi.spyOn(identity, "provisionGroup");
    renderApp("/admin/oidc");
    await screen.findByText("No providers configured");
    await user.click(await button("Add provider"));
    await user.selectOptions(await screen.findByLabelText("Template"), "zitadel");
    await user.type(screen.getByLabelText("Display name"), "ZITADEL");
    await user.type(screen.getByLabelText("Client ID"), "web");
    await user.click(screen.getByLabelText("Public client with PKCE"));
    expect(screen.queryByLabelText("Client secret")).toBeNull();
    expect(screen.getByLabelText("PKCE (S256)")).toBeChecked();
    expect(screen.getByLabelText("PKCE (S256)")).toBeDisabled();
    await user.click(screen.getByText("Claims and groups"));
    await user.click(screen.getByLabelText("Synchronize group memberships"));
    await user.click(await button("Save"));
    const group = await button("Provision group");
    const [p] = await identity.list();
    expect(p).toMatchObject({
      issuer_url: "https://auth.indentia.ai",
      map_groups_to_groups: true,
      pkce_enabled: true,
      has_secret: false,
      is_enabled: false,
    });
    await user.click(group);
    const dialog = within(await screen.findByRole("dialog"));
    await user.type(dialog.getByLabelText("Group name"), "developers");
    await user.click(dialog.getByRole("button", { name: "Provision group" }));
    expect(await screen.findByText("Group ready · developers")).toHaveAttribute("role", "status");
    expect(provision).toHaveBeenCalledWith(p.id, "developers");
  });
  it("guards configuration and does not request it as a non-admin", async () => {
    state.isAdmin = false;
    const spy = vi.spyOn(identity, "list");
    renderApp("/admin/oidc");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(spy).not.toHaveBeenCalled();
  });
  it("rejects insecure, credentialed and discovery URLs", () => {
    for (const s of [
      "http://example.org",
      "https://name@example.org",
      "https://example.org/.well-known/openid-configuration",
      "https://id.example.org/realms/test?key=1",
      "https://example.org/#here",
    ])
      expect(validIssuer(s)).toBe(false);
    expect(validIssuer("https://id.example.org/realms/Engineering")).toBe(true);
  });
});

describe("SSO sign-in", () => {
  it("shows enabled providers and local login without contacting a gateway in standalone mode", async () => {
    vi.stubEnv("VITE_STACK", "0");
    resetMockState(false);
    const gate = vi.spyOn(auth, "gate");
    server.use(
      http.get("*/api/v1/auth/sso/providers", () =>
        HttpResponse.json([
          { id: "1", name: "Keycloak", provider_type: "oidc" },
          { id: "2", name: "ZITADEL", provider_type: "oidc" },
        ]),
      ),
    );
    renderApp("/login");
    await button("Sign in with ZITADEL");
    await button("Sign in with Keycloak");
    expect(screen.getByLabelText("Username")).toBeVisible();
    expect(screen.queryByText("Sign in with your organization")).toBeNull();
    expect(gate).not.toHaveBeenCalled();
  });
  it.each(["/callback", "/auth/callback"])("exchanges once through %s and returns to a scoped link", async (path) => {
    resetMockState(false);
    sessionStorage.setItem("arsenal.sso.next", "/packages?project=alpha");
    const seen: unknown[] = [];
    server.use(
      http.post("*/api/v1/auth/sso/exchange", async ({ request }) => {
        seen.push(await request.json());
        state.signedIn = true;
        return HttpResponse.json({ expires_in: 900, access_token: "test" });
      }),
    );
    const { router } = renderApp(path + "?code=one-time");
    await waitFor(() => expect(router.state.location.pathname).toBe("/packages"));
    expect(router.state.location.search).toBe("?project=alpha");
    expect(sessionStorage.getItem("arsenal.sso.next")).toBeNull();
    expect(seen).toEqual([{ code: "one-time" }]);
  });
  it("honours a second factor after the callback", async () => {
    resetMockState(false);
    const user = userEvent.setup();
    server.use(
      http.post("*/api/v1/auth/sso/exchange", () => HttpResponse.json({ totp_required: true, totp_token: "pending" })),
      http.post("*/api/v1/auth/totp/verify", () => {
        state.signedIn = true;
        return HttpResponse.json({ expires_in: 900, access_token: "test" });
      }),
    );
    const { router } = renderApp("/callback?code=one-time&next=%2Fbuilds");
    await user.type(await screen.findByLabelText("Authentication code"), "123456");
    await user.click(await button("Verify"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/builds"));
  });
  it.each(["?error=access_denied", "?code=expired", ""])("offers local recovery on %s", async (search) => {
    resetMockState(false);
    server.use(
      http.post("*/api/v1/auth/sso/exchange", () => HttpResponse.json({ message: "Expired" }, { status: 401 })),
    );
    renderApp("/callback" + search);
    expect(await screen.findByRole("alert")).toHaveTextContent("SSO sign-in failed");
    expect(screen.getByRole("link", { name: "Back to sign-in" })).toHaveAttribute("href", "/login?local=1");
  });
  it("rejects redirects outside the application and login loops", () => {
    for (const bad of [
      "//host",
      "https://host",
      "/\\host",
      "/\t/host",
      "/../callback",
      "/AUTH/CALLBACK?code=x",
      "/logout",
      "/login#x",
    ])
      expect(safeNext(bad)).toBe("/");
  });
});

describe("sign-in page setting", () => {
  it("switches the sign-in page to SSO only and straight to a chosen provider", async () => {
    resetMockState(true);
    const patches: unknown[] = [];
    server.events.on("request:start", async ({ request }) => {
      if (request.method === "PATCH" && request.url.endsWith("/api/v1/admin/settings/system"))
        patches.push(await request.clone().json());
    });
    mockSignInPage({ mode: "form", sso_provider: null }, [
      { id: "z1", name: "ZITADEL" },
      { id: "k1", name: "Keycloak" },
    ]);
    const user = userEvent.setup();
    renderApp("/admin/oidc");
    const section = within(await screen.findByRole("region", { name: "Sign-in page" }));
    expect(await section.findByRole("radio", { name: /SSO buttons and sign-in form/ })).toBeChecked();
    expect(section.queryByText(/login\?local/)).toBeNull();

    await user.click(section.getByRole("radio", { name: /SSO button only/ }));
    expect(section.getByText(/\/login\?local$/)).toBeInTheDocument();
    await user.click(section.getByRole("radio", { name: /Straight to SSO/ }));
    expect(section.getByText(/with several enabled, the page shows the SSO buttons/)).toBeInTheDocument();
    await user.selectOptions(section.getByLabelText("Provider"), "k1");
    await user.click(section.getByRole("button", { name: "Save" }));
    expect(await section.findByText("Sign-in page saved.")).toBeInTheDocument();
    await waitFor(() => expect(patches).toEqual([{ login_page: { mode: "sso_redirect", sso_provider: "k1" } }]));
    server.events.removeAllListeners();
  });
});
