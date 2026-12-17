import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  agentLabel,
  diffCounts,
  diffRows,
  fileLocation,
  formatDuration,
  issueRows,
  matchesVariable,
  moduleRows,
  promoteBody,
  promoteProblems,
  releaseHistory,
  runTab,
  storedFiles,
  variables,
  vcsEntries,
  webLink,
  type PromoteDraft,
} from "./runModel";

const RUN = "/builds/arsenal-backend/42?project=alpha";
/** Waits until the run is loaded (the heading already shows while it loads). */
const heading = async () => {
  await screen.findByRole("tablist", { name: "Run details" });
  return screen.getByRole("heading", { level: 1, name: "arsenal-backend #42" });
};
const rowsOf = (table: HTMLElement) => within(table).getAllByRole("row").slice(1);
const tab = (name: string) => screen.getByRole("tab", { name });
/** The release history feed (the shell has lists of its own). */
const history = () => within(screen.getByText("Promotions, newest first").parentElement as HTMLElement).getByRole("list");

describe("build run model", () => {
  it("formats durations, agents and links", () => {
    expect(formatDuration(184_000)).toBe("3m 4s");
    expect(formatDuration(3_723_000)).toBe("1h 2m 3s");
    expect(formatDuration(4_000)).toBe("4s");
    expect(formatDuration(undefined)).toBeUndefined();
    expect(formatDuration(-1)).toBeUndefined();
    expect(agentLabel({ name: "Maven", version: "3" })).toBe("Maven 3");
    expect(agentLabel({ version: "3" })).toBeUndefined();
    expect(webLink("https://a")).toBe("https://a");
    expect(webLink("javascript:alert(1)")).toBeUndefined();
    expect(runTab("diff")).toBe("diff");
    expect(runTab("nope")).toBe("modules");
    expect(runTab(null)).toBe("modules");
  });

  it("reads modules, variables, VCS, issues and history", () => {
    expect(moduleRows({ modules: [{ artifacts: [{ name: "a" }] }, { id: " m " }] })).toEqual([
      { id: "#1", type: undefined, artifacts: [{ name: "a" }], dependencies: [] },
      { id: "m", type: undefined, artifacts: [], dependencies: [] },
    ]);
    expect(moduleRows(undefined)).toEqual([]);
    const v = variables({ properties: { "buildInfo.env.B": "2", "buildInfo.env.A": "1", "os.name": "Linux" } });
    expect(v.env).toEqual([
      { key: "A", value: "1" },
      { key: "B", value: "2" },
    ]);
    expect(v.system).toEqual([{ key: "os.name", value: "Linux" }]);
    expect(matchesVariable({ key: "JAVA_HOME", value: "/opt" }, "java")).toBe(true);
    expect(matchesVariable({ key: "X", value: "/OPT" }, "opt")).toBe(true);
    expect(matchesVariable({ key: "X", value: "y" }, "z")).toBe(false);
    expect(vcsEntries({ vcs: [{}], vcsRevision: "abc" })).toEqual([{ revision: "abc", url: undefined }]);
    expect(vcsEntries({ vcs: [{ branch: "main" }] })).toEqual([{ branch: "main" }]);
    expect(vcsEntries({})).toEqual([]);
    expect(issueRows({ issues: { affectedIssues: [{ key: "A-1" }, { summary: "no key" }] } })).toEqual([{ key: "A-1" }]);
    expect(
      releaseHistory({
        statuses: [{ status: "a", timestamp: "2026-01-01T00:00:00Z" }, { comment: "x" }, { status: "b", timestamp: "2026-01-02T00:00:00Z" }],
      }).map((s) => s.status),
    ).toEqual(["b", "a"]);
  });

  it("reads a diff and where files are stored", () => {
    const diff = {
      artifacts: { new: [{ name: "n", sha1: "1" }], updated: [{ name: "u", sha1: "2", diffSha1: "3" }], removed: [{ name: "r", sha1: "4" }] },
      properties: { updated: [{ key: "k", value: "new", diffValue: "old" }] },
    };
    expect(diffRows(diff, "artifacts").map(({ change, label, before, after }) => ({ change, label, before, after }))).toEqual([
      { change: "new", label: "n", before: undefined, after: "1" },
      { change: "updated", label: "u", before: "3", after: "2" },
      { change: "removed", label: "r", before: "4", after: undefined },
    ]);
    expect(diffRows(diff, "properties")[0]).toMatchObject({ label: "k", before: "old", after: "new" });
    expect(diffRows(undefined, "dependencies")).toEqual([]);
    expect(diffCounts(diff, "artifacts")).toEqual({ new: 1, updated: 1, removed: 1 });
    const stored = storedFiles(["https://h/artifactory/libs/org/a%20b/x.jar", "::bad", "https://h/artifactory/libs/org/again/x.jar"]);
    expect(stored.get("x.jar")).toEqual({ repo: "libs", path: "org/a b/x.jar" });
    expect(fileLocation({ name: "x.jar" }, stored)).toEqual({ repo: "libs", path: "org/a b/x.jar" });
    expect(fileLocation({ name: "y", originalDeploymentRepo: "r", path: "/p/y" }, stored)).toEqual({ repo: "r", path: "p/y" });
    expect(fileLocation({}, stored)).toBeUndefined();
  });

  it("checks a promotion", () => {
    const d: PromoteDraft = { status: " ", comment: "", sourceRepo: "a b", targetRepo: "", copy: true, artifacts: true, dependencies: false, dryRun: false };
    expect(promoteProblems(d)).toEqual({ status: "required", targetRepo: "required", sourceRepo: "invalid" });
    expect(promoteProblems({ ...d, status: "s", sourceRepo: "", targetRepo: "x/y" })).toEqual({ targetRepo: "invalid" });
    expect(promoteProblems({ ...d, status: "s", sourceRepo: "", artifacts: false })).toEqual({});
    expect(promoteBody({ ...d, status: " ok ", sourceRepo: "", targetRepo: " t ", comment: " c " })).toEqual({
      status: "ok",
      comment: "c",
      dryRun: false,
      sourceRepo: undefined,
      targetRepo: "t",
      copy: true,
      artifacts: true,
      dependencies: false,
      failFast: true,
    });
  });
});

describe("build run page", () => {
  beforeEach(() => {
    Object.assign(URL, { createObjectURL: vi.fn(() => "blob:mock"), revokeObjectURL: vi.fn() });
  });
  afterEach(() => vi.restoreAllMocks());

  it("is reachable from the runs and shows the run's details and modules", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/builds/arsenal-backend?project=alpha");
    // The runs table re-renders its cells while each run loads; click once they have.
    await waitFor(() => expect(screen.queryByText("Loading…")).not.toBeInTheDocument());
    await user.click(screen.getByRole("link", { name: "Open run 42 of arsenal-backend" }));
    expect(router.state.location.pathname).toBe("/builds/arsenal-backend/42");
    await heading();
    const details = screen.getByRole("region", { name: "Run details" });
    expect(details).toHaveTextContent("3m 4s");
    expect(details).toHaveTextContent("Maven 3.9.9");
    expect(details).toHaveTextContent("Generic CI 2.4");
    expect(within(details).getByRole("link", { name: /ci\.example\.test/ })).toHaveAttribute("href", "https://ci.example.test/arsenal-backend/runs/42");
    expect(screen.getByText("released")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Runs of arsenal-backend" })).toHaveAttribute("href", "/builds/arsenal-backend?project=alpha");
    expect(tab("Published modules")).toHaveAttribute("aria-selected", "true");
    const rows = rowsOf(screen.getByRole("table"));
    expect(rows.map((r) => within(r).getAllByRole("cell").map((c) => c.textContent))).toEqual([
      ["org.acme:demo:1.2.0", "maven", "2", "2"],
      ["org.acme:docs:1.2.0", "maven", "0", "0"],
    ]);
  });

  it("drills into a module's artifacts and dependencies, linked to the tree", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(RUN);
    await heading();
    await user.click(screen.getByRole("button", { name: "Open module org.acme:demo:1.2.0" }));
    expect(router.state.location.search).toContain("module=org.acme");
    const module = screen.getByRole("region", { name: "Module org.acme:demo:1.2.0" });
    const [artifacts, dependencies] = within(module).getAllByRole("table");
    // The jar is found through the build-artifacts search; the pom names its own repository and path.
    expect(await within(artifacts).findByRole("link", { name: "demo-1.2.0.jar" })).toHaveAttribute(
      "href",
      "/artifacts/libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.jar?project=alpha",
    );
    expect(within(artifacts).getByRole("link", { name: "demo-1.2.0.pom" })).toHaveAttribute("href", "/artifacts/libs-release-local/org/acme/demo/1.2.0/demo-1.2.0.pom?project=alpha");
    expect(within(artifacts).getByText("2".repeat(64))).toBeInTheDocument();
    expect(within(dependencies).getByText("com.example:lib:2.0")).toBeInTheDocument();
    expect(within(dependencies).getByText("test")).toBeInTheDocument();
    await user.click(within(module).getByRole("button", { name: "All modules" }));
    expect(screen.getByRole("button", { name: "Open module org.acme:docs:1.2.0" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Open module org.acme:docs:1.2.0" }));
    expect(screen.getByText("This module published no artifacts")).toBeInTheDocument();
  });

  it("keeps module rows unlinked when the storage lookup fails", async () => {
    server.use(http.post("*/artifactory/api/search/buildArtifacts", () => HttpResponse.json({ errors: [{ status: 500, message: "down" }] }, { status: 500 })));
    renderApp(`${RUN}&module=org.acme%3Ademo%3A1.2.0`);
    expect(await screen.findByText(/could not be looked up/)).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "demo-1.2.0.jar" })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "demo-1.2.0.pom" })).toBeInTheDocument();
  });

  it("shows environment, VCS, issues and the release history", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(RUN);
    await heading();
    await user.click(tab("Environment"));
    expect(router.state.location.search).toContain("tab=environment");
    const env = screen.getByRole("region", { name: "Environment variables" });
    expect(within(env).getByText("JAVA_HOME")).toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "System variables" })).getByText("os.name")).toBeInTheDocument();
    await user.type(screen.getByRole("textbox", { name: "Search variables" }), "java");
    expect(within(env).queryByText("CI")).not.toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "System variables" })).getByText("java.version")).toBeInTheDocument();
    await user.clear(screen.getByRole("textbox", { name: "Search variables" }));
    await user.type(screen.getByRole("textbox", { name: "Search variables" }), "zzz");
    expect(screen.getAllByText("No variable matches the search.")).toHaveLength(2);

    await user.click(tab("VCS"));
    expect(screen.getByText("a1b2c3d4e5f6")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open https://git.example.test/acme/demo.git (new tab)" })).toHaveAttribute("target", "_blank");

    await user.click(tab("Issues"));
    expect(screen.getByText("Issue tracker: Tracker 9")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open ACME-12 (new tab)" })).toHaveAttribute("href", "https://issues.example.test/ACME-12");
    expect(screen.getByText("Earlier run")).toBeInTheDocument();

    await user.click(tab("Release history"));
    const items = within(history()).getAllByRole("listitem");
    expect(items[0]).toHaveTextContent("released in libs-release-local");
    expect(items[0]).toHaveTextContent("by admin · Release 1.2.0");
    expect(items[1]).toHaveTextContent("staged in libs-staging-local");

    await user.click(tab("Evidence"));
    const evidence = await screen.findByRole("region", { name: "Evidence" });
    expect(await within(evidence).findByText("test-result")).toBeInTheDocument();
    expect(state.evidenceCalls).toContain("entity:build:arsenal-backend:42:alpha");
  });

  it("shows empty tabs for a run that collected nothing", async () => {
    const user = userEvent.setup();
    renderApp("/builds/nightly/2026.11.21");
    expect(await screen.findByText("This run published no modules")).toBeInTheDocument();
    for (const [name, text] of [
      ["Environment", "No variables were collected"],
      ["VCS", "No version control details"],
      ["Issues", "No issues"],
      ["Release history", "Not promoted yet"],
    ]) {
      await user.click(tab(name));
      expect(screen.getByText(text)).toBeInTheDocument();
    }
  });

  it("shows and downloads the raw build info", async () => {
    const user = userEvent.setup();
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    renderApp(`${RUN}&tab=json`);
    await heading();
    expect(screen.getByText(/"principal": "ci-bot"/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Download JSON" }));
    expect(URL.createObjectURL).toHaveBeenCalled();
    expect((click.mock.instances[0] as unknown as HTMLAnchorElement).download).toBe("arsenal-backend-42.json");
  });

  it("compares with another run", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(`${RUN}&tab=diff`);
    expect(await screen.findByText("Choose another run of this build to see what changed.")).toBeInTheDocument();
    await user.selectOptions(screen.getByRole("combobox", { name: "Compare with run" }), "41");
    expect(router.state.location.search).toContain("diff=41");
    const artifacts = await screen.findByRole("region", { name: "Artifacts" });
    expect(artifacts).toHaveTextContent("2 new, 0 updated, 1 removed");
    expect(within(artifacts).getByText("demo-1.1.0.jar")).toBeInTheDocument();
    const props = screen.getByRole("region", { name: "Properties" });
    expect(props).toHaveTextContent("2 new, 1 updated, 0 removed");
    const updated = within(props)
      .getAllByRole("row")
      .find((r) => r.textContent?.includes("buildInfo.env.JAVA_HOME"));
    expect(updated).toHaveTextContent("/opt/java/17");
    expect(updated).toHaveTextContent("/opt/java/21");
    expect(within(screen.getByRole("combobox", { name: "Compare with run" })).queryByRole("option", { name: "#42" })).not.toBeInTheDocument();
  });

  it("shows a failed diff with retry, and a build with one run", async () => {
    const user = userEvent.setup();
    state.brokenBuilds = ["diff:arsenal-backend/42"];
    const first = renderApp(`${RUN}&tab=diff&diff=41`);
    expect(await screen.findByRole("alert")).toHaveTextContent("Build diff unavailable");
    state.brokenBuilds = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("region", { name: "Artifacts" })).toBeInTheDocument();
    first.unmount();
    renderApp("/builds/arsenal-web/7?tab=diff");
    expect(await screen.findByText("Nothing to compare with")).toBeInTheDocument();
  });

  it("downloads the artifacts as a zip and shows a refusal", async () => {
    const user = userEvent.setup();
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const first = renderApp(RUN);
    await heading();
    await user.click(screen.getByRole("button", { name: "Download artifacts" }));
    await waitFor(() => expect(screen.getByText("The artifacts of arsenal-backend #42 were downloaded as a zip archive.")).toBeInTheDocument());
    expect((click.mock.instances[0] as unknown as HTMLAnchorElement).download).toBe("arsenal-backend-42.zip");
    expect(state.buildCalls).toContain("archive:arsenal-backend/42:zip");
    first.unmount();
    renderApp("/builds/arsenal-web/7?project=beta");
    await screen.findByRole("tablist", { name: "Run details" });
    await user.click(screen.getByRole("button", { name: "Download artifacts" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not find any build artifacts for build");
  });

  it("promotes a run after checking the form and shows refusals", async () => {
    const user = userEvent.setup();
    renderApp(RUN);
    await heading();
    await user.click(screen.getByRole("button", { name: "Promote…" }));
    const dialog = await screen.findByRole("dialog", { name: "Promote arsenal-backend #42" });
    await user.click(within(dialog).getByRole("button", { name: "Promote" }));
    expect(within(dialog).getByText("Enter a status.")).toBeInTheDocument();
    expect(within(dialog).getByText("Enter a target repository, or switch off artifacts and dependencies.")).toBeInTheDocument();
    await user.type(within(dialog).getByRole("textbox", { name: "Status" }), "qa");
    await user.type(within(dialog).getByRole("textbox", { name: /Target repository/ }), "nope-local");
    await user.click(within(dialog).getByRole("button", { name: "Promote" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Cannot find target repository nope-local");
    // Dry run first: nothing is recorded.
    await user.clear(within(dialog).getByRole("textbox", { name: /Target repository/ }));
    await user.type(within(dialog).getByRole("textbox", { name: /Target repository/ }), "libs-release-local");
    await user.click(within(dialog).getByRole("switch", { name: "Dry run" }));
    await user.click(within(dialog).getByRole("button", { name: "Run dry run" }));
    expect(await screen.findByText("Dry run for status qa passed; nothing was changed.")).toBeInTheDocument();
    expect(state.buildCalls).toContain("promote:arsenal-backend/42:qa:libs-release-local:copy:dry");

    await user.click(screen.getByRole("button", { name: "Promote…" }));
    const again = await screen.findByRole("dialog");
    await user.type(within(again).getByRole("textbox", { name: "Status" }), "qa");
    await user.type(within(again).getByRole("textbox", { name: /Target repository/ }), "libs-release-local");
    await user.click(within(again).getByRole("switch", { name: /^Copy/ }));
    await user.type(within(again).getByRole("textbox", { name: "Comment" }), "Ready for QA");
    await user.click(within(again).getByRole("button", { name: "Promote" }));
    expect(await screen.findByText("Promoted to libs-release-local with status qa.")).toBeInTheDocument();
    expect(state.buildCalls).toContain("promote:arsenal-backend/42:qa:libs-release-local:move");
    await user.click(tab("Release history"));
    await waitFor(() => expect(within(history()).getAllByRole("listitem")[0]).toHaveTextContent("qa in libs-release-local"));
    expect(history()).toHaveTextContent("Ready for QA");
  });

  it("hides Promote from non-admins but keeps the download", async () => {
    state.isAdmin = false;
    renderApp(RUN);
    await heading();
    expect(screen.getByRole("button", { name: "Download artifacts" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Promote…" })).not.toBeInTheDocument();
  });

  it("shows loading, not-found and error-with-retry states", async () => {
    const user = userEvent.setup();
    const first = renderApp(RUN);
    expect(screen.getByRole("status")).toHaveTextContent("Loading");
    await heading();
    first.unmount();
    const second = renderApp("/builds/arsenal-backend/99?project=alpha");
    expect(await screen.findByText("Run 99 of arsenal-backend was not found")).toBeInTheDocument();
    second.unmount();
    state.brokenBuilds = ["run:nightly/2026.11.21"];
    renderApp("/builds/nightly/2026.11.21");
    expect(await screen.findByRole("alert")).toHaveTextContent("Build info unavailable");
    state.brokenBuilds = [];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("tab", { name: "Published modules" })).toBeInTheDocument();
  });
});
