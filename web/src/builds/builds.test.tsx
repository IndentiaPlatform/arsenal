import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { releaseBundleFromBuild } from "./BuildPage";
import { buildPath, buildRows, byLastStarted, ciServer, keepProblem, lastSegment, latestStatus, matchesBuild, parseBuildInfo, renameProblem, runRows } from "./model";

const table = () => screen.findByRole("table");
const bodyRows = async () => within(await table()).getAllByRole("row").slice(1);
/** Waits until every cell has its data: the table re-renders its cells while runs load, so clicks wait for that. */
const loaded = () => waitFor(async () => expect(within(await table()).queryByText("Loading…")).not.toBeInTheDocument());
const cellsOf = (row: HTMLElement) => within(row).getAllByRole("cell").map((c) => c.textContent);
const jsonFile = (body: unknown, name = "build.json") =>
  new File([typeof body === "string" ? body : JSON.stringify(body)], name, { type: "application/json" });

describe("builds model", () => {
  it("reads names and numbers from list uris", () => {
    expect(lastSegment("/arsenal%20web")).toBe("arsenal web");
    expect(lastSegment("/42/")).toBe("42");
    expect(lastSegment("/%E0%A4%A")).toBe("%E0%A4%A");
    expect(lastSegment(undefined)).toBe("");
    expect(runRows([{ uri: "/2", started: "s" }, { uri: "/" }])).toEqual([{ number: "2", started: "s" }]);
  });

  it("merges the default list with each project's and sorts newest first", () => {
    const rows = buildRows(
      [{ uri: "/a", lastStarted: "2026-01-01T00:00:00Z" }, { uri: "/b" }, { uri: "/a" }],
      [["alpha", [{ uri: "/b", lastStarted: "2026-02-01T00:00:00Z" }, { uri: "/b" }]]],
    );
    expect(rows).toEqual([
      { name: "b", project: "alpha", lastStarted: "2026-02-01T00:00:00Z" },
      { name: "a", project: undefined, lastStarted: "2026-01-01T00:00:00Z" },
    ]);
    expect([...rows].reverse().sort(byLastStarted).map((r) => r.name)).toEqual(["b", "a"]);
    expect([{ name: "z" }, { name: "y" }].sort(byLastStarted).map((r) => r.name)).toEqual(["y", "z"]);
    expect(matchesBuild({ name: "Arsenal-Web" }, " web ")).toBe(true);
    expect(matchesBuild({ name: "nightly" }, "web")).toBe(false);
  });

  it("finds the latest promotion and the CI server", () => {
    expect(latestStatus(undefined)).toBeUndefined();
    expect(
      latestStatus({
        statuses: [
          { status: "staged", timestamp: "2026-01-01T00:00:00Z" },
          { status: "released", timestamp: "2026-01-02T00:00:00Z" },
          { comment: "no status" },
        ],
      })?.status,
    ).toBe("released");
    expect(ciServer({ agent: { name: "CI", version: "2" }, url: "https://ci/1" })).toEqual({ name: "CI 2", url: "https://ci/1" });
    expect(ciServer({ url: "javascript:alert(1)" })).toEqual({ name: undefined, url: undefined });
    expect(buildPath("a b", "1/2")).toBe("/builds/a%20b/1%2F2");
    expect(releaseBundleFromBuild("app", ["2", "1"], "alpha")).toBe("/release-bundles/new?source=builds&build=app&numbers=2%2C1&project=alpha");
  });

  it("checks build-info files, new names and the number of runs to keep", () => {
    expect(parseBuildInfo("{")).toEqual({ problem: "json" });
    expect(parseBuildInfo("[]")).toEqual({ problem: "json" });
    expect(parseBuildInfo('{"number":"1"}')).toEqual({ problem: "name" });
    expect(parseBuildInfo('{"name":"a","number":1}')).toEqual({ problem: "number" });
    expect(parseBuildInfo('{"name":"a","number":"1","started":"never"}')).toEqual({ problem: "started" });
    const ok = '{"name":"a","number":"1","started":"2026-11-20T16:38:37.445+0100"}';
    expect(parseBuildInfo(ok)).toEqual({ info: { name: "a", number: "1", text: ok } });
    expect(renameProblem(" ", "a", [])).toBe("required");
    expect(renameProblem("a", "a", [])).toBe("unchanged");
    expect(renameProblem("a/b", "a", [])).toBe("invalid");
    expect(renameProblem("b", "a", ["a", "b"])).toBe("taken");
    expect(renameProblem("c", "a", ["a", "b"])).toBeUndefined();
    expect(keepProblem("")).toBe("required");
    expect(keepProblem("0")).toBe("invalid");
    expect(keepProblem("1.5")).toBe("invalid");
    expect(keepProblem("3")).toBeUndefined();
  });
});

describe("builds list", () => {
  it("lists builds with their last run, project and runs, newest first", async () => {
    renderApp("/builds");
    expect(await screen.findByRole("heading", { level: 1, name: "Builds" })).toBeInTheDocument();
    await loaded();
    const rows = await bodyRows();
    expect(rows.map((r) => cellsOf(r)[0])).toEqual(["nightly", "arsenal-backend", "arsenal-web"]);
    const [nightly, backend] = rows;
    expect(cellsOf(nightly)).toEqual(expect.arrayContaining(["#2026.11.21", "Default", "2", "—None"]));
    expect(cellsOf(backend)).toEqual(expect.arrayContaining(["#42", "alpha", "3"]));
    expect(within(backend).getByRole("link", { name: "arsenal-backend" })).toHaveAttribute("href", "/builds/arsenal-backend?project=alpha");
    expect(within(backend).getByRole("link", { name: "Open run 42 of arsenal-backend" })).toHaveAttribute("href", "/builds/arsenal-backend/42?project=alpha");
    expect(screen.getByText("3 build(s)")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Upload build info" })).toBeInTheDocument();
  });

  it("follows the header project and searches by part of the name", async () => {
    const user = userEvent.setup();
    renderApp("/builds?project=alpha");
    expect((await bodyRows()).map((r) => cellsOf(r)[0])).toEqual(["arsenal-backend"]);
    const search = screen.getByRole("textbox", { name: "Search builds" });
    await user.type(search, "web");
    expect(await screen.findByText("No matching builds")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(search).toHaveValue("");
    expect(await table()).toBeInTheDocument();
  });

  it("shows the empty project, error-with-retry and failed run-count states", async () => {
    const user = userEvent.setup();
    state.projects.push({ project_key: "gamma", display_name: "Gamma" } as never);
    const first = renderApp("/builds?project=gamma");
    expect(await screen.findByText("Project gamma has no builds yet")).toBeInTheDocument();
    first.unmount();

    state.brokenBuilds = ["list:", "runs:nightly"];
    renderApp("/builds");
    expect(await screen.findByRole("alert")).toHaveTextContent("Build list unavailable");
    state.brokenBuilds = ["runs:nightly"];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    const rows = await bodyRows();
    await waitFor(() => expect(within(rows[0]).getAllByText("Unavailable")).toHaveLength(2));
  });

  it("hides the upload from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/builds");
    await table();
    expect(screen.queryByRole("button", { name: "Upload build info" })).not.toBeInTheDocument();
  });

  it("publishes build-info files after checking them", async () => {
    const user = userEvent.setup();
    renderApp("/builds?project=alpha");
    await table();
    await user.click(screen.getByRole("button", { name: "Upload build info" }));
    const dialog = await screen.findByRole("dialog", { name: "Upload build info" });
    expect(within(dialog).getByText("Publish build-info JSON files to project alpha.")).toBeInTheDocument();
    const input = within(dialog).getByLabelText("Build-info files");
    await user.upload(input, jsonFile({ number: "1" }, "bad.json"));
    expect(await within(dialog).findByText("The build info has no name.")).toBeInTheDocument();
    await user.upload(input, jsonFile({ name: "alpha-app", number: "5", started: "2026-11-22T08:00:00.000Z" }));
    await waitFor(() => expect(state.buildCalls).toEqual(["put:alpha-app/5:alpha"]));
    await user.click(within(dialog).getAllByRole("button", { name: "Close" })[0]);
    expect(await screen.findByText("1 build-info file(s) published.")).toBeInTheDocument();
    expect(await screen.findByRole("link", { name: "alpha-app" })).toBeInTheDocument();
  });

  it("shows a refused upload in the file list", async () => {
    const user = userEvent.setup();
    server.use(http.put("*/artifactory/api/build", () => HttpResponse.json({ errors: [{ status: 403, message: "Deploy rights needed" }] }, { status: 403 })));
    renderApp("/builds");
    await table();
    await user.click(screen.getByRole("button", { name: "Upload build info" }));
    const dialog = await screen.findByRole("dialog", { name: "Upload build info" });
    await user.upload(within(dialog).getByLabelText("Build-info files"), jsonFile({ name: "x", number: "1", started: "2026-11-22T08:00:00Z" }));
    expect(await within(dialog).findByText("Deploy rights needed")).toBeInTheDocument();
  });
});

describe("build page", () => {
  it("lists runs with status and CI server, reachable from the list", async () => {
    const user = userEvent.setup();
    renderApp("/builds?project=alpha");
    await loaded();
    await user.click(screen.getByRole("link", { name: "arsenal-backend" }));
    expect(await screen.findByRole("heading", { level: 1, name: "arsenal-backend" })).toBeInTheDocument();
    await loaded();
    const rows = await bodyRows();
    expect(rows.map((r) => cellsOf(r)[1])).toEqual(["#42", "#41", "#40"]);
    expect(within(rows[0]).getByText("released")).toHaveAttribute("title", "In libs-release-local");
    expect(within(rows[1]).getByText("Not promoted")).toBeInTheDocument();
    const ci = within(rows[0]).getByRole("link", { name: "Open run 42 on the CI server (new tab)" });
    expect(ci).toHaveAttribute("href", "https://ci.example.test/arsenal-backend/runs/42");
    expect(ci).toHaveAttribute("target", "_blank");
    // No agent and no web address: nothing to show.
    expect(cellsOf(rows[2])[4]).toBe("—None");
    expect(screen.getByRole("link", { name: "All builds" })).toHaveAttribute("href", "/builds?project=alpha");
  });

  it("creates a release bundle from the selected runs", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/builds/arsenal-backend?project=alpha");
    const create = await screen.findByRole("button", { name: "Create release bundle" });
    expect(create).toBeDisabled();
    await loaded();
    await user.click(screen.getByRole("checkbox", { name: "Select run 42" }));
    await user.click(screen.getByRole("checkbox", { name: "Select run 40" }));
    expect(screen.getByText("2 of 3 selected")).toBeInTheDocument();
    await user.click(create);
    expect(router.state.location.pathname).toBe("/release-bundles/new");
    expect(Object.fromEntries(new URLSearchParams(router.state.location.search))).toEqual({ source: "builds", build: "arsenal-backend", numbers: "42,40", project: "alpha" });
  });

  it("deletes selected runs with their artifacts and shows a refusal", async () => {
    const user = userEvent.setup();
    renderApp("/builds/arsenal-backend?project=alpha");
    await loaded();
    await user.click(screen.getByRole("checkbox", { name: "Select every run on this page" }));
    await user.click(screen.getByRole("checkbox", { name: "Select run 42" }));
    await user.click(screen.getByRole("button", { name: "Delete" }));
    server.use(http.post("*/artifactory/api/build/delete", () => HttpResponse.json({ errors: [{ status: 403, message: "Not allowed" }] }, { status: 403 }), { once: true }));
    let dialog = await screen.findByRole("alertdialog", { name: "Delete 2 run(s) of arsenal-backend?" });
    expect(within(dialog).getByText("Runs #41, #40 and their build info are deleted.")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("checkbox", { name: "Also delete the artifacts these runs published" }));
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByText("Not allowed")).toBeInTheDocument();
    dialog = screen.getByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("2 run(s) of arsenal-backend deleted.")).toBeInTheDocument();
    expect(state.buildCalls).toEqual(["delete:arsenal-backend:41,40:artifacts"]);
    await waitFor(async () => expect((await bodyRows()).map((r) => cellsOf(r)[1])).toEqual(["#42"]));
  });

  it("deletes the whole build and returns to the list", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/builds/nightly");
    await user.click(await screen.findByRole("button", { name: "More actions" }));
    await user.click(await screen.findByRole("menuitem", { name: "Delete build" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete build nightly?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Build nightly was deleted.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/builds");
    expect(state.buildCalls).toEqual(["delete:nightly:2026.11.21,2026.11.20:all"]);
    await waitFor(async () => expect((await bodyRows()).map((r) => cellsOf(r)[0])).not.toContain("nightly"));
  });

  it("renames a build after checking the name", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/builds/arsenal-web?project=beta");
    await user.click(await screen.findByRole("button", { name: "More actions" }));
    await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
    const dialog = await screen.findByRole("dialog", { name: "Rename build arsenal-web" });
    const field = within(dialog).getByRole("textbox", { name: "New name" });
    await user.click(within(dialog).getByRole("button", { name: "Rename" }));
    expect(within(dialog).getByText("The name did not change.")).toBeInTheDocument();
    await user.clear(field);
    await user.type(field, "web/ui");
    expect(within(dialog).getByText("A build name cannot contain /.")).toBeInTheDocument();
    await user.clear(field);
    await user.type(field, "arsenal-ui");
    await user.click(within(dialog).getByRole("button", { name: "Rename" }));
    expect(await screen.findByRole("heading", { level: 1, name: "arsenal-ui" })).toBeInTheDocument();
    expect(screen.getByText("Build arsenal-web is now arsenal-ui.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/builds/arsenal-ui");
    expect(state.buildCalls).toEqual(["rename:arsenal-web:arsenal-ui"]);
  });

  it("discards old runs", async () => {
    const user = userEvent.setup();
    renderApp("/builds/arsenal-backend?project=alpha");
    await user.click(await screen.findByRole("button", { name: "More actions" }));
    await user.click(await screen.findByRole("menuitem", { name: "Discard old runs…" }));
    const dialog = await screen.findByRole("dialog", { name: "Discard old runs of arsenal-backend" });
    const count = within(dialog).getByRole("spinbutton", { name: "Runs to keep" });
    await user.clear(count);
    await user.type(count, "0");
    expect(within(dialog).getByText("Enter a whole number of at least 1.")).toBeInTheDocument();
    await user.clear(count);
    await user.type(count, "1");
    await user.click(within(dialog).getByRole("button", { name: "Discard" }));
    expect(await screen.findByText("Kept the newest 1 run(s) of arsenal-backend.")).toBeInTheDocument();
    expect(state.buildCalls).toEqual(["retention:arsenal-backend:1"]);
    await waitFor(async () => expect(await bodyRows()).toHaveLength(1));
  });

  it("hides admin actions from non-admins but keeps Create release bundle", async () => {
    state.isAdmin = false;
    renderApp("/builds/nightly");
    expect(await screen.findByRole("button", { name: "Create release bundle" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Delete" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "More actions" })).not.toBeInTheDocument();
  });

  it("shows not-found, error-with-retry and unreadable-run states", async () => {
    const user = userEvent.setup();
    const first = renderApp("/builds/missing?project=alpha");
    expect(await screen.findByText("Build missing was not found")).toBeInTheDocument();
    expect(screen.getByText("Project alpha has no build with this name.")).toBeInTheDocument();
    first.unmount();

    state.brokenBuilds = ["runs:nightly", "run:nightly/2026.11.20"];
    renderApp("/builds/nightly");
    expect(await screen.findByRole("alert")).toHaveTextContent("Build runs unavailable");
    state.brokenBuilds = ["run:nightly/2026.11.20"];
    await user.click(screen.getByRole("button", { name: "Retry" }));
    const rows = await bodyRows();
    await waitFor(() => expect(within(rows[1]).getAllByText("Unavailable")).toHaveLength(2));
  });
});
