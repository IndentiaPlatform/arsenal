import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { activeItem, sectionForPath, visibleSections } from "./nav";
import { appPathFor } from "./SpaLinks";
import { routes } from "./router";
import { withScope } from "./scope";

const sidebar = () => screen.getByRole("navigation", { name: "Section navigation" });

describe("nav model", () => {
  it("hides Administration from non-admins", () => {
    expect(visibleSections(false).map((s) => s.id)).toEqual(["platform"]);
    expect(visibleSections(true).map((s) => s.id)).toEqual(["platform", "admin"]);
  });

  it("maps paths to sections and the longest matching item", () => {
    expect(sectionForPath("/admin/settings/mail")).toBe("admin");
    expect(sectionForPath("/administrator")).toBe("platform");
    expect(activeItem("/")?.id).toBe("overview");
    expect(activeItem("/artifacts/libs/a/b")?.id).toBe("artifacts");
    expect(activeItem("/admin/repositories/new")?.id).toBe("admin-repositories");
    expect(activeItem("/nope")).toBeUndefined();
  });

  it("carries the project scope over", () => {
    expect(withScope("/builds", undefined)).toBe("/builds");
    expect(withScope("/builds", "alpha")).toBe("/builds?project=alpha");
    expect(withScope("/search?q=x", "a b")).toBe("/search?q=x&project=a+b");
  });

  it("routes only links to our own pages", () => {
    const origin = "http://localhost:3000";
    expect(appPathFor("/admin/settings?project=a", origin, routes)).toBe("/admin/settings?project=a");
    expect(appPathFor("/tokens", origin, routes)).toBe("/tokens");
    expect(appPathFor("https://elsewhere.example/tokens", origin, routes)).toBeNull();
    expect(appPathFor("/handbook/intro", origin, routes)).toBeNull();
    // The in-app documentation is one of our pages.
    expect(appPathFor("/docs/concepts/index#top", origin, routes)).toBe("/docs/concepts/index#top");
  });
});

describe("shell", () => {
  it("names the server that answered in the header, the footer and the tab title", async () => {
    renderApp("/");
    expect(await screen.findByTitle("Server: arsenal-mock")).toHaveTextContent("arsenal-mock");
    expect(screen.getByRole("contentinfo")).toHaveTextContent("arsenal-mock");
    await waitFor(() => expect(document.title).toMatch(/· Arsenal \(arsenal-mock\)$/));
  });

  it("shows no server name when the version endpoint does not give one", async () => {
    server.use(
      http.get("*/artifactory/api/system/version", () => HttpResponse.json({ version: "0.0.0-mock", revision: "mock" })),
    );
    renderApp("/");
    expect(await screen.findByRole("heading", { name: "Overview" })).toBeInTheDocument();
    expect(screen.queryByTitle(/^Server: /)).not.toBeInTheDocument();
    expect(document.title).not.toMatch(/\(/);
  });

  it("shows Platform and Administration to admins, with the sidebar of the active section", async () => {
    renderApp("/");
    expect(await screen.findByRole("heading", { name: "Overview" })).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "Administration" }).length).toBeGreaterThan(0);
    const nav = sidebar();
    expect(within(nav).getByText("Platform")).toBeInTheDocument();
    for (const name of ["Overview", "Artifacts", "Packages", "Builds", "Release Lifecycle", "Search"]) {
      expect(within(nav).getByRole("button", { name })).toBeInTheDocument();
    }
    expect(within(nav).getByRole("button", { name: "Overview" })).toHaveAttribute("aria-current", "page");
  });

  it("switches the sidebar to Administration on admin pages", async () => {
    renderApp("/admin/lifecycle");
    expect(await screen.findByRole("heading", { level: 1, name: "Stages & Lifecycle" })).toBeInTheDocument();
    const nav = sidebar();
    for (const name of ["Repositories", "Replications", "Users", "Groups", "Permissions", "Projects", "Stages & Lifecycle", "Settings", "Monitoring"]) {
      expect(within(nav).getByRole("button", { name })).toBeInTheDocument();
    }
  });

  it("hides Administration from non-admins and guards admin routes", async () => {
    state.isAdmin = false;
    renderApp("/admin/projects");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("link", { name: "Administration" })).not.toBeInTheDocument();
    expect(within(sidebar()).getByText("Platform")).toBeInTheDocument();
    expect(within(sidebar()).queryByRole("button", { name: "Monitoring" })).not.toBeInTheDocument();
  });

  it("navigates from the sidebar by keyboard and keeps the project scope", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/?project=alpha");
    await screen.findByRole("heading", { name: "Overview" });
    within(sidebar()).getByRole("button", { name: "Builds" }).focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(router.state.location.pathname).toBe("/builds"));
    expect(router.state.location.search).toBe("?project=alpha");
    expect(await screen.findByRole("heading", { name: "Builds" })).toBeInTheDocument();
  });

  it("routes header links through the router", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/");
    await screen.findByRole("heading", { name: "Overview" });
    await user.click(screen.getAllByRole("link", { name: "Administration" })[0]);
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/repositories"));
  });

  it("shows breadcrumbs for the section and page", async () => {
    renderApp("/admin/monitoring");
    const crumbs = await screen.findByRole("navigation", { name: "Breadcrumbs" });
    expect(within(crumbs).getByRole("link", { name: "Administration" })).toHaveAttribute("href", "/admin/repositories");
    expect(within(crumbs).getByText("Monitoring")).toBeInTheDocument();
  });

  it("offers access tokens in the user menu", async () => {
    renderApp("/");
    await screen.findByRole("heading", { name: "Overview" });
    // The session menu opens on click; its extra section links to /tokens.
    const trigger = await screen.findByRole("button", { name: /user menu|account|gebruikersmenu/i });
    await userEvent.setup().click(trigger);
    expect(await screen.findByRole("menuitem", { name: "Access tokens" })).toHaveAttribute("href", "/tokens");
    expect(screen.getByRole("menuitem", { name: "Edit profile" })).toHaveAttribute("href", "/profile");
    expect(screen.getByRole("menuitem", { name: "Generate token" })).toHaveAttribute("href", "/profile?generate=1");
  });
});

describe("project selector", () => {
  it("lists projects and scopes the page by ?project=", async () => {
    const user = userEvent.setup();
    // A page without the artifact browser: its resize handles claim every
    // pointer event in jsdom (all boxes are 0×0).
    const { router } = renderApp("/search?type=builds&q=arsenal");
    expect(await screen.findByRole("link", { name: "arsenal-web" })).toBeInTheDocument();
    const box = await screen.findByRole("combobox", { name: "Project scope" });
    await waitFor(() => expect(box).toBeEnabled());
    await user.click(box);
    await user.click(await screen.findByRole("option", { name: "Alpha" }));
    await waitFor(() => expect(router.state.location.search).toBe("?type=builds&q=arsenal&project=alpha"));
    expect(await screen.findByRole("link", { name: "arsenal-backend" })).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("link", { name: "arsenal-web" })).not.toBeInTheDocument());

    await user.click(box);
    await user.click(await screen.findByRole("option", { name: "All projects" }));
    await waitFor(() => expect(router.state.location.search).toBe("?type=builds&q=arsenal"));
  });

  it("shows the scoped project from the URL", async () => {
    renderApp("/artifacts?project=beta");
    const box = await screen.findByRole("combobox", { name: "Project scope" });
    await waitFor(() => expect(box).toHaveValue("Beta"));
  });

  it("offers a retry when projects cannot be loaded", async () => {
    let fail = true;
    server.use(
      http.get("*/access/api/v1/projects", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "boom" }] }, { status: 500 }) : HttpResponse.json([]),
      ),
    );
    renderApp("/");
    const retry = await screen.findByRole("button", { name: "Projects unavailable, retry" });
    fail = false;
    await userEvent.setup().click(retry);
    expect(await screen.findByRole("combobox", { name: "Project scope" })).toBeInTheDocument();
  });
});
