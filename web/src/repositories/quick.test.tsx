import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { plannedRepos, prefixProblem, quickConfig, runQuick, urlProblems, type QuickResult } from "./quickModel";

const repo = (key: string) => state.repos.find((r) => r.key === key);

describe("quick setup model", () => {
  it("checks the prefix and plans local, remote and virtual per type", () => {
    expect(prefixProblem("")).toBe("required");
    expect(prefixProblem("a".repeat(21))).toBe("length");
    expect(prefixProblem("team a")).toBe("chars");
    expect(prefixProblem(" team ")).toBeUndefined();
    expect(plannedRepos("team", ["npm", "go"]).map((p) => p.key)).toEqual([
      "team-npm-local",
      "team-npm-remote",
      "team-npm-virtual",
      "team-go-local",
      "team-go-remote",
      "team-go-virtual",
    ]);
    expect(urlProblems(["npm", "rpm", "go"], { npm: "https://registry.npmjs.org", go: "ftp://x" })).toEqual({ rpm: "required", go: "url" });
  });

  it("builds the bodies: remote with its URL, virtual over the created members", () => {
    const [local, remote, virtual] = plannedRepos("t", ["maven"]);
    expect(quickConfig(local, "", {})).toMatchObject({ key: "t-maven-local", rclass: "local", packageType: "maven", repoLayoutRef: "maven-2-default" });
    expect(quickConfig(remote, " https://repo1.maven.org/maven2/ ", {})).toMatchObject({ rclass: "remote", url: "https://repo1.maven.org/maven2/" });
    expect(quickConfig(virtual, "", { local: "t-maven-local", remote: "t-maven-remote" })).toMatchObject({
      rclass: "virtual",
      repositories: ["t-maven-local", "t-maven-remote"],
      defaultDeploymentRepo: "t-maven-local",
    });
    expect(quickConfig(virtual, "", { remote: "t-maven-remote" })).not.toHaveProperty("defaultDeploymentRepo");
  });

  it("goes on after a failure and skips a virtual without members", async () => {
    const planned = plannedRepos("t", ["npm"]);
    const updates: QuickResult[][] = [];
    const out = await runQuick(planned, { npm: "https://registry.npmjs.org" }, () => Promise.reject(new Error("nope")), (r) => updates.push(r));
    expect(out.map((r) => r.status)).toEqual(["error", "error", "skipped"]);
    expect(out[0].message).toBe("nope");
    expect(updates[0].every((r) => r.status === "queued")).toBe(true);
  });
});

describe("quick setup page", () => {
  it("creates local, remote and virtual for each chosen type and links to them", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/quick");
    expect(await screen.findByRole("heading", { name: "Quick repository setup" })).toBeInTheDocument();
    const group = screen.getByRole("group", { name: "Package types" });
    expect(screen.getByRole("button", { name: /Continue/ })).toBeDisabled();
    await user.click(within(group).getByRole("switch", { name: "npm" }));
    await user.click(within(group).getByRole("switch", { name: "Go" }));
    expect(screen.getByText("2 package types chosen.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Continue/ }));

    const prefix = await screen.findByRole("textbox", { name: "Name prefix" });
    expect(screen.getByRole("textbox", { name: "npm upstream URL" })).toHaveValue("https://registry.npmjs.org");
    expect(screen.getByRole("textbox", { name: "Go upstream URL" })).toHaveValue("https://proxy.golang.org");
    await user.type(prefix, "a".repeat(21));
    expect(screen.getByText("Use at most 20 characters.")).toBeInTheDocument();
    await user.clear(prefix);
    await user.type(prefix, "team");
    const planned = screen.getByRole("list", { name: "Repositories to create" });
    await waitFor(() => expect(within(planned).getAllByText("Free")).toHaveLength(6));
    expect(within(planned).getByText("team-go-virtual")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Continue/ }));

    expect(await screen.findByText(/6 repositories will be created for 2 package types/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Create repositories/ }));

    expect(await screen.findByText("6 of 6 repositories created.", undefined, { timeout: 3000 })).toBeInTheDocument();
    expect(repo("team-npm-remote")).toMatchObject({ rclass: "remote", url: "https://registry.npmjs.org" });
    expect(repo("team-go-virtual")).toMatchObject({ rclass: "virtual", repositories: ["team-go-local", "team-go-remote"], defaultDeploymentRepo: "team-go-local" });
    const links = screen.getByRole("navigation", { name: "Created repositories" });
    expect(within(links).getByRole("link", { name: "Open team-npm-virtual" })).toHaveAttribute("href", "/admin/repositories/virtual/team-npm-virtual/edit");
    expect(JSON.parse(localStorage.getItem("arsenal.repositories.recent") ?? "[]")).toContain("team-go-virtual");
  });

  it("blocks keys that exist and asks for a URL where no upstream is known", async () => {
    state.repos.push({ key: "libs-rpm-local", rclass: "local", packageType: "rpm" });
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/quick");
    await user.click(await screen.findByRole("switch", { name: "RPM" }));
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    await user.type(await screen.findByRole("textbox", { name: "Name prefix" }), "libs");
    expect(await screen.findByText(/These keys already exist: libs-rpm-local/)).toBeInTheDocument();
    expect(screen.getByText("Enter the upstream URL.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Continue/ })).toBeDisabled();
  });

  it("reports each failed repository and still creates the others", async () => {
    server.use(
      http.put("*/artifactory/api/repositories/:key", ({ params }) =>
        params.key === "x-pypi-remote" ? HttpResponse.json({ errors: [{ status: 400, message: "Upstream refused" }] }, { status: 400 }) : undefined,
      ),
    );
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/quick");
    await user.click(await screen.findByRole("switch", { name: "PyPI" }));
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    await user.type(await screen.findByRole("textbox", { name: "Name prefix" }), "x");
    await waitFor(() => expect(screen.getAllByText("Free")).toHaveLength(3));
    await user.click(screen.getByRole("button", { name: /Continue/ }));
    await user.click(await screen.findByRole("button", { name: /Create repositories/ }));

    expect(await screen.findByText("2 of 3 repositories created.", undefined, { timeout: 3000 })).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent("1 repositories were not created.");
    expect(screen.getByText(/Upstream refused/)).toBeInTheDocument();
    expect(repo("x-pypi-virtual")).toMatchObject({ repositories: ["x-pypi-local"] });
    await user.click(screen.getByRole("button", { name: "Set up more" }));
    expect(screen.getByRole("group", { name: "Package types" })).toBeInTheDocument();
  });

  it("opens from the New repository menu", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories");
    const trigger = await screen.findByRole("button", { name: /New repository/ });
    trigger.focus();
    await user.keyboard("{Enter}");
    await user.click(await screen.findByRole("menuitem", { name: /Quick setup/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/repositories/new/quick"));
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/repositories/new/quick");
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Package types" })).not.toBeInTheDocument();
  });
});
