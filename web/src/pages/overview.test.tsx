import { screen, within, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { ONBOARDING_KEY } from "./GetStartedCard";

const kpis = () => screen.getByRole("group", { name: "Key figures" });

describe("overview", () => {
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
    server.use(http.get("*/artifactory/api/repositories", () => HttpResponse.json([])));
    renderApp("/?project=beta");
    expect(await screen.findByText("This project has no repositories yet")).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "Create a repository" }).length).toBeGreaterThan(0);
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
