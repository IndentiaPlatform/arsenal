import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import type { PlanDetails } from "../api/registryBuilds";

const plan = { key: "catalog", project: 42, branch: "main", image: "docker-hosted/team/catalog", dockerfile: "ci/Dockerfile" };
const commit = "a".repeat(40);
const digest = "sha256:" + "b".repeat(64);
const run = { id: 55, commit, status: "published", digest, url: "https://gitlab.example.org/catalog/-/pipelines/55" };
const route = "*/api/v1/registry-builds";

function setup(data: PlanDetails, locale: "en" | "nl" = "en") {
  server.use(
    http.get(route, () => HttpResponse.json([plan])),
    http.get(route + "/catalog", () => HttpResponse.json(data)),
  );
  renderApp("/builds", locale);
  return userEvent.setup();
}

describe("registry builds", () => {
  it("submits only the displayed commit, confirms the published digest and toggles the push trigger", async () => {
    const data: PlanDetails = { head: commit, hook_enabled: false, hook_configured: true, latest: null };
    const user = setup(data);
    let scheduled: unknown;
    let hook: unknown;
    server.use(
      http.post(route + "/catalog", async ({ request }) => {
        scheduled = await request.json();
        data.latest = run;
        return HttpResponse.json({ ...run, status: "pending", digest: null }, { status: 202 });
      }),
      http.put(route + "/catalog/trigger", async ({ request }) => {
        hook = await request.json();
        data.hook_enabled = true;
        return HttpResponse.json({ enabled: true });
      }),
    );
    await user.click(await screen.findByRole("button", { name: "Container builds" }));
    const dialog = within(await screen.findByRole("dialog"));
    await user.click(await dialog.findByRole("button", { name: "Build image" }));
    expect(await dialog.findByText("Published")).toBeVisible();
    expect(scheduled).toEqual({ commit });
    expect(dialog.getByText(plan.image + "@" + digest)).toBeInTheDocument();
    expect(dialog.getByRole("link", { name: "GitLab #55" })).toHaveAttribute("href", run.url);
    expect(dialog.getByRole("button", { name: "Build image" })).toBeDisabled();
    expect(dialog.getByText(/registry-hooks\/catalog/)).toBeVisible();
    const toggle = dialog.getByRole("switch", { name: "Build on Git push" });
    await user.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(hook).toEqual({ enabled: true });
  });
  it("distinguishes unverified publication in Dutch and disables an unconfigured webhook", async () => {
    const user = setup(
      { head: commit, hook_enabled: false, hook_configured: false, latest: { ...run, digest: null, status: "unverified" } },
      "nl",
    );
    await user.click(await screen.findByRole("button", { name: "Containerimages bouwen" }));
    expect(await screen.findByText("Publicatie onbevestigd")).toBeVisible();
    expect(screen.getByRole("switch", { name: "Bouwen bij een Git-push" })).toBeDisabled();
  });
  it("retains a failed launch error in the dialog", async () => {
    const user = setup({
      head: commit,
      hook_enabled: false,
      hook_configured: true,
      latest: { ...run, digest: null, status: "failed" },
    });
    server.use(
      http.post(route + "/catalog", () =>
        HttpResponse.json({ errors: [{ status: 409, message: "Branch moved" }] }, { status: 409 }),
      ),
    );
    await user.click(await screen.findByRole("button", { name: "Container builds" }));
    await user.click(await screen.findByRole("button", { name: "Retry build" }));
    expect(await screen.findByText("Branch moved")).toBeVisible();
  });
  it("does not offer registry build control to a regular user", async () => {
    state.isAdmin = false;
    renderApp("/builds");
    await screen.findByRole("table");
    expect(screen.queryByRole("button", { name: "Container builds" })).not.toBeInTheDocument();
  });
});
