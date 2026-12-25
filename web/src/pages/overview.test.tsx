import { screen, within, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { ONBOARDING_KEY } from "./GetStartedCard";

const kpis = () => screen.getByRole("group", { name: "Key figures" });
const recentUrl = "*/artifactory/api/v1/packages/index/recent";
const modified = "2026-03-16T08:30:00Z";
const stamp = { computedAt: modified, ageSeconds: 0, refreshing: false };
const release = { type: "npm", typeLabel: "npm", name: "@team/app", version: "2.1.0", repo: "npm-local", modified };
const image = { type: "docker", typeLabel: "Docker", name: "team/api", version: "build-17", repo: "docker-hosted", modified };

describe("overview", () => {
  it("links recent packages and images to the exact version and expands each list separately", async () => {
    state.isAdmin = false;
    const packages = [release, ...Array.from({ length: 5 }, (_, i) => ({ ...release, name: "tool-" + i }))];
    server.use(http.get(recentUrl, () => HttpResponse.json({ ...stamp, packages, images: [image] })));
    renderApp("/");
    const list = within(await screen.findByRole("region", { name: "Recent packages" }));
    const images = within(screen.getByRole("region", { name: "Recent container images" }));
    expect(list.getAllByRole("link")).toHaveLength(5);
    expect(list.getByRole("link", { name: /@team\/app/ })).toHaveAttribute("href", "/packages/npm/%40team%2Fapp/2.1.0");
    expect(images.getByRole("link", { name: /team\/api/ })).toHaveAttribute("href", "/packages/docker/team%2Fapi/build-17");
    expect(images.getByText("Docker · docker-hosted")).toBeInTheDocument();
    expect(images.getByText("build-17").closest("a")?.querySelector("time")).toHaveAttribute("datetime", modified);
    expect(images.queryByRole("button")).not.toBeInTheDocument();
    const user = userEvent.setup();
    await user.click(list.getByRole("button", { name: "Show more" }));
    expect(list.getAllByRole("link")).toHaveLength(6);
    await user.click(list.getByRole("button", { name: "Show less" }));
    expect(list.getAllByRole("link")).toHaveLength(5);
  });

  it("requests only the project's repositories and preserves the project when navigating", async () => {
    const calls: string[] = [];
    server.use(http.get(recentUrl, ({ request }) => {
      calls.push(new URL(request.url).searchParams.get("repos") ?? "unscoped");
      const pkg = { ...release, type: "maven", typeLabel: "Maven", name: "com.example:cli", repo: "libs-release-local" };
      return HttpResponse.json({ ...stamp, packages: [pkg], images: [] });
    }));
    renderApp("/?project=alpha", "nl");
    const list = within(await screen.findByRole("region", { name: "Recente pakketten" }));
    expect(calls).toEqual(["libs-release-local"]);
    expect(list.getByRole("link")).toHaveAttribute("href", "/packages/maven/com.example%3Acli/2.1.0?project=alpha");
    expect(screen.getByText("Nog geen containerimages.")).toBeInTheDocument();
  });

  it("recovers from a publication request failure and refreshes the same lists", async () => {
    let responses = 0;
    server.use(http.get(recentUrl, () => {
      responses++;
      if (responses === 1) return HttpResponse.json({ errors: [{ message: "index unavailable" }] }, { status: 503 });
      return HttpResponse.json({ ...stamp, packages: [], images: [{ ...image, version: "build-" + responses }] });
    }));
    renderApp("/");
    const user = userEvent.setup();
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("index unavailable");
    await user.click(within(alert).getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("build-2")).toBeInTheDocument();
    expect(screen.getByText("No packages yet.")).toBeInTheDocument();
    await user.click(within(kpis()).getByRole("button", { name: "Refresh" }));
    expect(await screen.findByText("build-3")).toBeInTheDocument();
  });

  it.each(["", "alpha"])("requests five recent builds for the selected project '%s'", async (project) => {
    const calls: URLSearchParams[] = [];
    server.use(http.get("*/artifactory/api/build", ({ request }) => {
      calls.push(new URL(request.url).searchParams);
      return HttpResponse.json({ builds: [{ uri: "/example-build", lastStarted: modified }] });
    }));
    renderApp(project ? "/?project=alpha" : "/");
    expect(await screen.findByText("example-build")).toBeInTheDocument();
    expect(calls.map((q) => [q.get("project"), q.get("recent")])).toEqual([[project || null, "5"]]);
  });

  it("dates the instance storage figures with the server calculation time", async () => {
    server.use(http.get("*/artifactory/api/storageinfo", () => HttpResponse.json({
      computedAt: modified,
      binariesSummary: { artifactsCount: "42", binariesSize: "2 GB" },
    })));
    renderApp("/");
    const figures = within(await screen.findByRole("group", { name: "Key figures" }));
    const count = await figures.findByText("42");
    const title = count.closest("dd")?.title;
    expect(title).toMatch(/^Calculated at .*2026/);
    expect(figures.getByText("2 GB").closest("dd")).toHaveAttribute("title", title);
  });

  it("shows status, version, repository and storage figures", async () => {
    renderApp("/");
    expect(await screen.findByRole("heading", { name: "Overview" })).toBeInTheDocument();
    expect(await within(kpis()).findByText("4.4 GB")).toBeInTheDocument();
    expect(within(kpis()).getByText("15")).toBeInTheDocument();
    expect(within(kpis()).getByText("of 100 GB")).toBeInTheDocument();
    expect(within(kpis()).getByText("14")).toBeInTheDocument();
    expect(within(kpis()).getByText("Online")).toBeInTheDocument();
    expect(screen.getByText("Signed in as Arsenal Admin")).toBeInTheDocument();
  });

  it("counts only the scoped project's repositories", async () => {
    renderApp("/?project=alpha");
    await screen.findByRole("heading", { name: "Overview" });
    const label = await within(kpis()).findByText("Repositories");
    await waitFor(() => expect(label.nextElementSibling).toHaveTextContent(/^1$/));
  });

  it("sorts the repository table from its column headers", async () => {
    renderApp("/");
    await screen.findByRole("heading", { name: "Overview" });
    const table = await screen.findByRole("table");
    const user = userEvent.setup();
    const expectOrder = (keys: string[]) => {
      const rows = within(table).getAllByRole("row").slice(1);
      expect(rows).toHaveLength(keys.length);
      rows.forEach((row, i) => {
        expect(within(row).getByRole("link", { name: keys[i] })).toBeInTheDocument();
      });
    };
    expect(within(table).getByRole("columnheader", { name: "Storage" })).toHaveAttribute("aria-sort", "descending");
    expectOrder(["libs-release-local", "docker-local", "pypi-local", "ansible-local", "chef-local", "conda-local"]);

    await user.click(within(table).getByRole("button", { name: "Name" }));
    expect(within(table).getByRole("columnheader", { name: "Name" })).toHaveAttribute("aria-sort", "ascending");
    expectOrder(["ansible-local", "chef-local", "conda-local", "cran-local", "debian-local", "docker-local"]);

    await user.click(within(table).getByRole("button", { name: "Name" }));
    expect(within(table).getByRole("columnheader", { name: "Name" })).toHaveAttribute("aria-sort", "descending");
    expectOrder(["skills-local", "pypi-local", "npm-remote", "libs-virtual", "libs-release-local", "libs-federated"]);

    await user.click(within(table).getByRole("button", { name: "Storage" }));
    expect(within(table).getByRole("columnheader", { name: "Storage" })).toHaveAttribute("aria-sort", "descending");
    expectOrder(["libs-release-local", "docker-local", "pypi-local", "ansible-local", "chef-local", "conda-local"]);
  });

  it("shows an error with retry when storage figures fail", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/storageinfo", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "storage down" }] }, { status: 500 }) : HttpResponse.json({}),
      ),
    );
    renderApp("/");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("storage down");
    fail = false;
    await userEvent.setup().click(within(alert).getByRole("button", { name: "Retry" }));
    await screen.findByRole("heading", { name: "Overview" });
    expect(await within(kpis()).findAllByText("—")).toHaveLength(2);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows an empty state when the project has no repositories", async () => {
    const recent = vi.fn(() => HttpResponse.json({ ...stamp, packages: [], images: [] }));
    server.use(http.get("*/artifactory/api/repositories", () => HttpResponse.json([])), http.get(recentUrl, recent));
    renderApp("/?project=beta");
    expect(await screen.findByText("This project has no repositories yet")).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "Create a repository" }).length).toBeGreaterThan(0);
    expect(recent).not.toHaveBeenCalled();
  });

  it("offers admins a dismissible Get started checklist", async () => {
    renderApp("/");
    const card = await screen.findByRole("region", { name: "Get started" });
    expect(within(card).getByRole("link", { name: "Create a repository" })).toHaveAttribute("href", "/admin/repositories");
    expect(within(card).getByRole("link", { name: "Add users" })).toBeInTheDocument();
    expect(within(card).getByRole("link", { name: "Set the base URL" })).toBeInTheDocument();
    expect(within(card).getByText("Done")).toBeInTheDocument();
    await userEvent.setup().click(within(card).getByRole("button", { name: "Hide" }));
    expect(screen.queryByRole("region", { name: "Get started" })).not.toBeInTheDocument();
    expect(localStorage.getItem(ONBOARDING_KEY)).toBe("1");
  });

  it("does not show Get started or admin links to non-admins", async () => {
    state.isAdmin = false;
    const storage=vi.fn(() => HttpResponse.json({}));
    server.use(http.get("*/artifactory/api/storageinfo",storage));
    server.use(http.get("*/artifactory/api/repositories", () => HttpResponse.json([])));
    renderApp("/");
    expect(await screen.findByText("No repositories yet")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Get started" })).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Create a repository" })).not.toBeInTheDocument();
    expect(storage).not.toHaveBeenCalled();
  });

  it("renders the shell in Dutch", async () => {
    renderApp("/", "nl");
    expect(await screen.findByRole("heading", { name: "Overzicht" })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Sectienavigatie" })).toBeInTheDocument();
    expect(await screen.findByRole("combobox", { name: "Projectbereik" })).toBeInTheDocument();
  });
});
