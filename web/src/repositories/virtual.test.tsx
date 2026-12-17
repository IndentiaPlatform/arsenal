import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it } from "vitest";
import type { RepositoryConfig } from "../api";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  canInclude,
  closesCycle,
  configDiff,
  createBody,
  fieldProblems,
  memberProblem,
  move,
  newConfig,
  resolutionOrder,
  splitPatterns,
  tabsFor,
  withDefaults,
  type Candidate,
} from "./editorModel";

const repo = (key: string) => state.repos.find((r) => r.key === key);
const add = (...configs: RepositoryConfig[]) => state.repos.push(...configs);
const cand = (key: string, kind: Candidate["kind"], packageType = "maven"): Candidate => ({ key, kind, packageType });
const known = (...cs: Candidate[]) => new Map(cs.map((c) => [c.key, c]));

describe("virtual repository model", () => {
  it("fills the virtual defaults per package type and has only Basic and Advanced", () => {
    expect(newConfig("virtual", "maven")).toMatchObject({
      rclass: "virtual",
      repositories: [],
      defaultDeploymentRepo: "",
      artifactoryRequestsCanRetrieveRemoteArtifacts: false,
      virtualRetrievalCachePeriodSecs: 600,
      pomRepositoryReferencesCleanupPolicy: "discard_active_reference",
      forceMavenAuthentication: false,
      repoLayoutRef: "maven-2-default",
    });
    const npm = newConfig("virtual", "npm");
    expect(npm).toMatchObject({ externalDependenciesEnabled: false, externalDependenciesPatterns: ["**"] });
    expect(npm.pomRepositoryReferencesCleanupPolicy).toBeUndefined();
    expect(npm.url).toBeUndefined();
    expect(npm.xrayIndex).toBeUndefined();
    expect(tabsFor("virtual")).toEqual(["basic", "advanced"]);
    expect(withDefaults({ key: "v", rclass: "virtual", packageType: "npm", repositories: ["a"] })).toMatchObject({
      repositories: ["a"],
      externalDependenciesPatterns: ["**"],
    });
  });

  it("validates the deployment target and the cache period and drops an empty target on create", () => {
    const v = { ...newConfig("virtual", "maven"), key: "all", repositories: ["a"] };
    expect(fieldProblems(v)).toEqual({});
    expect(fieldProblems({ ...v, defaultDeploymentRepo: "b" })).toEqual({ defaultDeploymentRepo: "notMember" });
    expect(fieldProblems({ ...v, virtualRetrievalCachePeriodSecs: "10m" })).toEqual({ virtualRetrievalCachePeriodSecs: "number" });
    expect(createBody(v)).not.toHaveProperty("defaultDeploymentRepo");
    expect(createBody({ ...v, defaultDeploymentRepo: "a" })).toMatchObject({ defaultDeploymentRepo: "a" });
    expect(configDiff(v, { ...v, repositories: ["b", "a"] })).toEqual({ repositories: ["b", "a"] });
  });

  it("includes members of the same package type (any for generic), never itself", () => {
    expect(canInclude({ key: "all", packageType: "maven" }, cand("x", "local"))).toBe(true);
    expect(canInclude({ key: "all", packageType: "maven" }, cand("x", "local", "npm"))).toBe(false);
    expect(canInclude({ key: "all", packageType: "generic" }, cand("x", "local", "npm"))).toBe(true);
    expect(canInclude({ key: "all", packageType: "maven" }, cand("all", "virtual"))).toBe(false);
  });

  it("finds missing members and cycles through nested virtuals", () => {
    const nested = new Map([
      ["outer", ["inner"]],
      ["inner", ["all", "lib"]],
      ["loop-a", ["loop-b"]],
      ["loop-b", ["loop-a"]],
    ]);
    expect(closesCycle("all", "outer", nested)).toBe(true);
    expect(closesCycle("all", "loop-a", nested)).toBe(false);
    const avail = known(cand("outer", "virtual"), cand("lib", "local"));
    expect(memberProblem({ key: "all", repositories: ["lib"] }, avail, nested)).toBeUndefined();
    expect(memberProblem({ key: "all", repositories: ["gone"] }, avail, nested)).toBe("missing");
    expect(memberProblem({ key: "all", repositories: ["gone"] }, undefined, nested)).toBeUndefined();
    expect(memberProblem({ key: "all", repositories: ["outer"] }, avail, nested)).toBe("cycle");
  });

  it("computes the effective resolution order: nested members in place, locals before remotes, once each", () => {
    const avail = known(cand("central", "remote"), cand("rel", "local"), cand("snap", "local"), cand("nested", "virtual"), cand("fed", "federated"), cand("dark", "virtual"));
    const nested = new Map([["nested", ["central", "snap", "nested"]]]);
    expect(resolutionOrder(["central", "rel", "nested", "fed", "dark"], avail, nested)).toEqual([
      { key: "rel", kind: "local", via: undefined },
      { key: "snap", kind: "local", via: "nested" },
      { key: "fed", kind: "federated", via: undefined },
      { key: "dark", kind: "virtual", via: undefined },
      { key: "central", kind: "remote", via: undefined },
    ]);
  });

  it("moves list items and splits pattern text", () => {
    expect(move(["a", "b", "c"], 0, 2)).toEqual(["b", "c", "a"]);
    expect(move(["a", "b", "c"], 2, -5)).toEqual(["c", "a", "b"]);
    expect(move(["a"], 3, 0)).toEqual(["a"]);
    expect(splitPatterns(" a/** ,\nb ,, ")).toEqual(["a/**", "b"]);
  });
});

describe("virtual repository editor", () => {
  beforeEach(() => {
    add(
      { key: "maven-central", rclass: "remote", packageType: "maven", url: "https://repo.maven.test", description: "Upstream" },
      { key: "libs-snapshot-local", rclass: "local", packageType: "maven" },
    );
  });

  it("creates a Maven virtual: members of its type only, ordered, with a deployment target", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/new/virtual");
    expect(await screen.findByRole("heading", { name: "New virtual repository" })).toBeInTheDocument();
    await user.click(within(await screen.findByRole("radiogroup", { name: "Package type" })).getByRole("radio", { name: "Maven" }));
    await user.click(screen.getByRole("button", { name: /Continue/ }));

    await user.type(await screen.findByRole("textbox", { name: "Repository key" }), "libs-all");
    expect(await screen.findByText("The key is free.")).toBeInTheDocument();

    const available = await screen.findByRole("list", { name: "Available repositories" });
    const offered = within(available)
      .getAllByRole("listitem")
      .map((li) => li.textContent);
    expect(offered.some((x) => x?.includes("maven-central"))).toBe(true);
    expect(offered.some((x) => x?.includes("libs-virtual"))).toBe(true);
    expect(offered.some((x) => x?.includes("npm-remote"))).toBe(false);
    expect(screen.getByText("No repositories included yet. An empty virtual repository serves nothing.")).toBeInTheDocument();
    expect(screen.getByText("Include a local repository to deploy through the virtual repository.")).toBeInTheDocument();

    await user.type(screen.getByRole("searchbox", { name: "Filter available repositories" }), "upstream");
    expect(within(available).getAllByRole("listitem")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Add maven-central" }));
    expect(screen.getByText("No available repository matches the filter.")).toBeInTheDocument();
    await user.clear(screen.getByRole("searchbox", { name: "Filter available repositories" }));
    await user.click(screen.getByRole("button", { name: "Add libs-release-local" }));
    expect(screen.getByText("libs-release-local added at position 2.")).toBeInTheDocument();

    // Locals are searched before remotes, whatever the list order.
    const order = screen.getByRole("list", { name: "Effective resolution order" });
    expect(within(order).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["libs-release-local (Local)", "maven-central (Remote)"]);

    await user.click(screen.getByRole("button", { name: "Move libs-release-local up" }));
    expect(screen.getByText("libs-release-local moved to position 1 of 2.")).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "libs-release-local, position 1 of 2" })).toHaveFocus();
    expect(screen.getByRole("button", { name: "Move libs-release-local up" })).toBeDisabled();

    await user.selectOptions(screen.getByRole("combobox", { name: "Default deployment repository" }), "libs-release-local");
    expect(within(screen.getByRole("combobox", { name: "Default deployment repository" })).queryByRole("option", { name: "maven-central" })).toBeNull();
    await user.click(screen.getByRole("button", { name: /Continue/ }));

    await user.selectOptions(await screen.findByRole("combobox", { name: "Remove repository references from POMs" }), "nothing");
    await user.click(screen.getByRole("switch", { name: "Require authentication" }));
    await user.click(screen.getByRole("button", { name: /Create repository/ }));

    expect(await screen.findByText("Repository libs-all created.", undefined, { timeout: 3000 })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Basic" })).toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "Replications" })).not.toBeInTheDocument();
    expect(repo("libs-all")).toMatchObject({
      rclass: "virtual",
      packageType: "maven",
      repositories: ["libs-release-local", "maven-central"],
      defaultDeploymentRepo: "libs-release-local",
      pomRepositoryReferencesCleanupPolicy: "nothing",
      forceMavenAuthentication: true,
    });
  });

  it("opens from the New repository menu of the list", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/repositories");
    const trigger = await screen.findByRole("button", { name: /New repository/ });
    trigger.focus();
    await user.keyboard("{Enter}");
    await user.click(await screen.findByRole("menuitem", { name: "Virtual repository" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/admin/repositories/new/virtual"));
  });

  it("reorders with Alt+Arrow keys and by dragging, then saves only the member list", async () => {
    let sent: unknown;
    server.use(
      http.post("*/artifactory/api/repositories/:key", async ({ request }) => {
        sent = await request.clone().json();
        return undefined;
      }),
    );
    const user = userEvent.setup();
    renderApp("/admin/repositories/virtual/libs-virtual/edit");
    expect(await screen.findByRole("heading", { name: "Edit libs-virtual" })).toBeInTheDocument();
    expect(await screen.findByRole("tab", { name: "Advanced" })).toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "Replications" })).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "Multi-site" })).not.toBeInTheDocument();
    await user.click(await screen.findByRole("button", { name: "Add maven-central" }));
    await user.click(screen.getByRole("button", { name: "Add libs-snapshot-local" }));

    const first = screen.getByRole("group", { name: "libs-release-local, position 1 of 3" });
    first.focus();
    await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
    expect(screen.getByRole("group", { name: "libs-release-local, position 2 of 3" })).toHaveFocus();
    await user.keyboard("{Alt>}{End}{/Alt}");
    expect(screen.getByRole("group", { name: "libs-release-local, position 3 of 3" })).toHaveFocus();

    // Drag libs-snapshot-local onto the first row.
    const dragged = screen.getByRole("group", { name: "libs-snapshot-local, position 2 of 3" });
    const target = screen.getByRole("group", { name: "maven-central, position 1 of 3" });
    fireEvent.dragStart(dragged, { dataTransfer: { setData: () => {}, effectAllowed: "" } });
    fireEvent.dragOver(target);
    fireEvent.drop(target);
    expect(screen.getByRole("group", { name: "libs-snapshot-local, position 1 of 3" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(sent).toEqual({ repositories: ["libs-snapshot-local", "maven-central", "libs-release-local"] }));
    expect(await screen.findByText("Changes to libs-virtual saved.")).toBeInTheDocument();
  });

  it("clears the deployment target when its repository is removed", async () => {
    const user = userEvent.setup();
    renderApp("/admin/repositories/virtual/libs-virtual/edit");
    const select = await screen.findByRole("combobox", { name: "Default deployment repository" });
    await waitFor(() => expect(select).toHaveValue("libs-release-local"));
    expect(screen.getByText("Deployment target")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Remove libs-release-local" }));
    expect(select).toHaveValue("");
    expect(screen.getByText("libs-release-local removed.")).toBeInTheDocument();
    expect(screen.getByText("Nothing is resolved yet: include at least one repository.")).toBeInTheDocument();
  });

  it("refuses a member that includes the repository itself", async () => {
    add({ key: "libs-outer", rclass: "virtual", packageType: "maven", repositories: ["libs-virtual"] });
    const user = userEvent.setup();
    renderApp("/admin/repositories/virtual/libs-virtual/edit");
    await user.click(await screen.findByRole("button", { name: "Add libs-outer" }));
    expect(await screen.findByText("Includes this repository")).toBeInTheDocument();
    expect(screen.getByText(/so resolution would go round in a loop/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Remove libs-outer" }));
    expect(screen.queryByText("Includes this repository")).not.toBeInTheDocument();
  });

  it("shows nested virtual members in the resolution order", async () => {
    add({ key: "libs-outer", rclass: "virtual", packageType: "maven", repositories: ["libs-virtual", "maven-central"] });
    renderApp("/admin/repositories/virtual/libs-outer/edit");
    const order = await screen.findByRole("list", { name: "Effective resolution order" });
    await waitFor(() =>
      expect(within(order).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
        "libs-release-local (Local) · through libs-virtual",
        "maven-central (Remote)",
      ]),
    );
  });

  it("marks a stored member that is no longer available", async () => {
    add({ key: "libs-broken", rclass: "virtual", packageType: "maven", repositories: ["gone-local"] });
    renderApp("/admin/repositories/virtual/libs-broken/edit");
    expect(await screen.findByText("Not available")).toBeInTheDocument();
    expect(screen.getByText(/Remove the repositories marked Not available/)).toBeInTheDocument();
  });

  it("lists every package type for a generic virtual", async () => {
    add({ key: "files-virtual", rclass: "virtual", packageType: "generic", repositories: [] });
    renderApp("/admin/repositories/virtual/files-virtual/edit");
    expect(await screen.findByRole("button", { name: "Add npm-remote" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add pypi-local" })).toBeInTheDocument();
  });

  it("edits the npm external dependency settings on the Advanced tab", async () => {
    add({ key: "npm-virtual", rclass: "virtual", packageType: "npm", repositories: ["npm-remote"] });
    let sent: unknown;
    server.use(
      http.post("*/artifactory/api/repositories/:key", async ({ request }) => {
        sent = await request.clone().json();
        return undefined;
      }),
    );
    const user = userEvent.setup();
    renderApp("/admin/repositories/virtual/npm-virtual/edit?tab=advanced");
    await user.click(await screen.findByRole("switch", { name: "Rewrite external dependencies" }));
    const patterns = screen.getByRole("textbox", { name: "Allowed dependency patterns" });
    await user.clear(patterns);
    await user.type(patterns, "github.test/**, ");
    expect(patterns).toHaveValue("github.test/**, ");
    const cache = screen.getByRole("textbox", { name: "Metadata cache period (seconds)" });
    await user.clear(cache);
    await user.type(cache, "1h");
    expect(screen.getByText("Enter a whole number of 0 or more.")).toBeInTheDocument();
    await user.clear(cache);
    await user.type(cache, "60");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(sent).toMatchObject({ externalDependenciesEnabled: true, externalDependenciesPatterns: ["github.test/**"], virtualRetrievalCachePeriodSecs: 60 }),
    );
  });

  it("shows an error with retry when the repositories cannot be listed", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/repositories", () => (fail ? HttpResponse.json({ errors: [{ status: 500, message: "List down" }] }, { status: 500 }) : undefined)),
    );
    const user = userEvent.setup();
    renderApp("/admin/repositories/virtual/libs-virtual/edit");
    expect(await screen.findByText("List down")).toBeInTheDocument();
    fail = false;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("button", { name: "Add maven-central" })).toBeInTheDocument();
  });

  it("shows the server's refusal of a member list", async () => {
    server.use(http.post("*/artifactory/api/repositories/:key", () => HttpResponse.json({ errors: [{ status: 400, message: "Member refused" }] }, { status: 400 })));
    const user = userEvent.setup();
    renderApp("/admin/repositories/virtual/libs-virtual/edit");
    await user.click(await screen.findByRole("button", { name: "Add maven-central" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Member refused")).toBeInTheDocument();
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp("/admin/repositories/new/virtual");
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
  });
});
