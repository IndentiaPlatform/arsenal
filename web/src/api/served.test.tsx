import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { visibleSections } from "../app/nav";
import { renderApp } from "../test/render";
import manifest from "./backend-routes.json";
import { served, servedAll } from "./served";

/**
 * The UI as a backend with the probed routes sees it: features whose call is
 * unserved are hidden. The other component tests run with every feature shown
 * (`VITE_SHOW_UNSERVED=1`, as the mocks serve every call).
 */
describe("features on a backend that does not route their calls", () => {
  beforeEach(() => vi.stubEnv("VITE_SHOW_UNSERVED", ""));
  afterEach(() => vi.unstubAllEnvs());

  it("served() follows the manifest, and the test flag shows everything", () => {
    expect(manifest.unserved.length).toBeGreaterThan(0);
    expect(served("GET /artifactory/api/system/configuration")).toBe(false);
    expect(served("GET /artifactory/api/repositories")).toBe(true);
    expect(servedAll("GET /artifactory/api/repositories", "POST /artifactory/api/trash/empty")).toBe(false);
    vi.stubEnv("VITE_SHOW_UNSERVED", "1");
    expect(served("GET /artifactory/api/system/configuration")).toBe(true);
  });

  it("leave unserved pages out of the navigation", () => {
    const admin = visibleSections(true).find((s) => s.id === "admin")!.items.map((i) => i.id);
    expect(admin).not.toContain("admin-logs");
    expect(admin).not.toContain("admin-support");
    expect(admin).not.toContain("admin-backups");
    expect(admin).not.toContain("admin-system-transfer");
    expect(admin).toContain("admin-users");
    expect(admin).toContain("admin-maintenance");
  });

  it("list only the settings pages the server can serve", async () => {
    renderApp("/admin/settings");
    expect(await screen.findByRole("link", { name: "Security settings" })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "General settings" })).not.toBeInTheDocument();
  });

  it("show a notice instead of a page whose calls are unserved", async () => {
    renderApp("/admin/settings/general");
    expect(await screen.findByText("Not available on this server")).toBeInTheDocument();
  });

  it("drop the signing key and trusted key tabs and the unserved bulk user actions", async () => {
    const user = userEvent.setup();
    const { unmount } = renderApp("/admin/security/keys");
    expect(await screen.findByRole("tab", { name: "Key pairs", selected: true })).toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "Signing key" })).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "Public keys" })).not.toBeInTheDocument();
    unmount();
    renderApp("/admin/users");
    expect(await screen.findByRole("button", { name: /new user/i })).toBeInTheDocument();
    // Unlocking every user is served; expiring every password is not.
    await user.click(screen.getByRole("button", { name: "All users" }));
    expect(await screen.findByRole("menuitem", { name: "Unlock all users" })).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "Expire all passwords" })).not.toBeInTheDocument();
  });

  it("hide the model hub on the full registry and name its runtime", async () => {
    const admin = visibleSections(true).find((s) => s.id === "admin")!.items.map((i) => i.id);
    expect(admin).not.toContain("models");
    renderApp("/admin/models");
    expect(await screen.findByText("Available on the IndentiaDB runtime")).toBeInTheDocument();
  });

  it("keep the garbage collection run when the maintenance schedules are unserved", async () => {
    renderApp("/admin/maintenance");
    expect(await screen.findByRole("button", { name: "Run garbage collection now" })).toBeInTheDocument();
    expect(screen.queryByText("Optimise storage")).not.toBeInTheDocument();
    expect(screen.queryByText("Prune unreferenced data")).not.toBeInTheDocument();
  });
});
