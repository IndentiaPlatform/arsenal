import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { lifecycle } from "../api";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { archiveUrl, exportEvents, exportPhase, exportRequest, isZip, MAPPING_TEMPLATES, mappingProblems, type MappingRow } from "./exportModel";

const PAGE = "/release-bundles/arsenal-release/1.2.0?project=alpha";
const KEY = "arsenal-release/1.2.0";
const DIALOG = "Export arsenal-release 1.2.0";
const DROP = "Drop an exported archive here or click to choose one";

/** Node `File`s for upload tests (see deploy.test.tsx: msw's XHR interceptor cannot read jsdom files). */
const NODE_BUFFER: string = "node:buffer";
const { File: NodeFile } = (await import(/* @vite-ignore */ NODE_BUFFER)) as { File: typeof File };
const zip = (bytes: string, name = "arsenal-release-0.9.0.zip") => new NodeFile([bytes], name, { type: "application/zip" });

const row = (id: number, input: string, output: string): MappingRow => ({ id, input, output });

async function openExport(user: ReturnType<typeof userEvent.setup>) {
  renderApp(PAGE);
  await screen.findByRole("tab", { name: "Timeline" });
  await user.click(screen.getByRole("button", { name: "Actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Export…" }));
  return screen.findByRole("dialog", { name: DIALOG });
}

describe("export model", () => {
  it("checks path mappings, ignoring blank rows", () => {
    const problems = mappingProblems([
      row(1, "", ""),
      row(2, "", "x/$1"),
      row(3, "a/(.*", "b/$1"),
      row(4, "^a/(.*)$", " "),
      row(5, "^a/(.*)$", "b/$1"),
      row(6, "^a/(.*)$", "c/$1"),
    ]);
    expect([...problems]).toEqual([
      [2, "inputRequired"],
      [3, "inputInvalid"],
      [4, "outputRequired"],
      [6, "duplicate"],
    ]);
    expect(mappingProblems(Object.values(MAPPING_TEMPLATES).map((m, i) => row(i, m.input, m.output))).size).toBe(0);
  });

  it("builds the request from the filled-in rows", () => {
    expect(exportRequest([row(1, " ", "")])).toEqual({});
    expect(exportRequest([row(1, " ^a/(.*)$ ", " b/$1 "), row(2, "", "")])).toEqual({ modifications: { mappings: [{ input: "^a/(.*)$", output: "b/$1" }] } });
  });

  it("reads the export state, its archive link and timeline events", () => {
    expect(exportPhase(undefined)).toBe("none");
    expect(exportPhase({ status: "NOT_TRIGGERED" })).toBe("none");
    expect(exportPhase({ status: "in_progress" })).toBe("running");
    expect(exportPhase({ status: "COMPLETED" })).toBe("done");
    expect(exportPhase({ status: "FAILED" })).toBe("failed");
    expect(archiveUrl({ download_url: "/x/a b.zip" }, "https://h.test")).toBe("https://h.test/x/a%20b.zip");
    expect(archiveUrl({ relative_url: "x/a.zip" }, "https://h.test/")).toBe("https://h.test/x/a.zip");
    expect(archiveUrl({ download_url: "https://cdn.test/a.zip" }, "https://h.test")).toBe("https://cdn.test/a.zip");
    expect(archiveUrl({}, "https://h.test")).toBeUndefined();
    expect(exportEvents({ status: "NOT_TRIGGERED" }, undefined)).toEqual([]);
    expect(exportEvents({ status: "IN_PROGRESS" }, undefined).map((e) => [e.kind, e.status])).toEqual([["exported", "PROCESSING"]]);
    const after = exportEvents(undefined, { exported: "2026-11-22T10:00:00.000Z", by: "admin", at: "2026-11-22T11:00:00.000Z" });
    expect(after.map((e) => [e.kind, e.archiveDeleted ?? false])).toEqual([
      ["exported", true],
      ["exportDeleted", false],
    ]);
    expect(isZip({ name: "a.ZIP" })).toBe(true);
    expect(isZip({ name: "a.tar", type: "application/zip" })).toBe(true);
    expect(isZip({ name: "a.tar" })).toBe(false);
  });
});

describe("export api", () => {
  it("answers 404 for a version that was never exported and lists the call shapes", async () => {
    await expect(lifecycle.exportStatus("arsenal-release", "1.2.0")).rejects.toMatchObject({ status: 404 });
    await lifecycle.exportVersion("arsenal-release", "1.2.0", { modifications: { mappings: [{ input: "^(.*)$", output: "x/$1" }] } }, "alpha");
    expect(state.exportCalls).toEqual([`export:${KEY}:1`]);
    await expect(lifecycle.exportVersion("arsenal-release", "1.1.0-rc.1", {})).rejects.toMatchObject({ status: 400 });
  });
});

describe("export window", () => {
  it("exports with a mapping from a template and follows the export until the archive is ready", async () => {
    const user = userEvent.setup();
    const dialog = await openExport(user);
    expect(within(dialog).getByText("No mappings: files keep their paths.")).toBeInTheDocument();
    await user.selectOptions(within(dialog).getByRole("combobox", { name: "Template" }), "Move to another repository");
    await user.click(within(dialog).getByRole("button", { name: "Add from template" }));
    const input = within(dialog).getByRole("textbox", { name: "Path pattern of mapping 1" });
    expect(input).toHaveValue("^source-repo/(.*)$");
    await user.clear(input);
    await user.type(input, "^libs-release-local/(.*)$");
    await user.click(within(dialog).getByRole("button", { name: "Export" }));
    expect(await within(dialog).findByText("The export has started.")).toBeInTheDocument();
    expect(await within(dialog).findByRole("progressbar")).toBeInTheDocument();
    expect(state.exportCalls).toEqual([`export:${KEY}:1`]);
    const download = await within(dialog).findByRole("link", { name: "Download archive" }, { timeout: 5000 });
    expect(download).toHaveAttribute("href", `${window.location.origin}/artifactory/release-bundle-exports/arsenal-release/1.2.0.zip`);
    expect(download).toHaveAttribute("download", "arsenal-release-1.2.0.zip");
    expect(within(dialog).getByRole("button", { name: "Copy link to the archive" })).toBeInTheDocument();
    // The timeline behind the window shows the export.
    await user.keyboard("{Escape}");
    expect(await screen.findByRole("button", { name: /^Exported/ })).toBeInTheDocument();
  });

  it("checks mappings inline and focuses the first problem", async () => {
    const user = userEvent.setup();
    const dialog = await openExport(user);
    await user.click(within(dialog).getByRole("button", { name: "Add mapping" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Path pattern of mapping 1" }), "a/(.*");
    await user.click(within(dialog).getByRole("button", { name: "Export" }));
    expect(within(dialog).getByText("This is not a valid regular expression.")).toBeInTheDocument();
    expect(within(dialog).getByRole("textbox", { name: "Path pattern of mapping 1" })).toHaveFocus();
    expect(state.exportCalls).toEqual([]);
    await user.click(within(dialog).getByRole("button", { name: "Remove mapping 1" }));
    await user.click(within(dialog).getByRole("button", { name: "Export" }));
    await waitFor(() => expect(state.exportCalls).toEqual([`export:${KEY}:0`]));
  });

  it("deletes the archive after a confirmation and keeps the export on the timeline", async () => {
    state.bundleExports[KEY] = { status: "COMPLETED", exported: "2026-11-22T10:00:00.000Z", exported_by: "admin", download_url: "/artifactory/x/1.2.0.zip" };
    const user = userEvent.setup();
    const dialog = await openExport(user);
    await user.click(await within(dialog).findByRole("button", { name: "Delete archive…" }));
    expect(within(dialog).getByRole("button", { name: "Keep it" })).toHaveFocus();
    await user.click(within(dialog).getByRole("button", { name: "Delete archive" }));
    expect(await within(dialog).findByRole("button", { name: "Export" })).toBeInTheDocument();
    expect(state.exportCalls).toEqual([`delete-export:${KEY}`]);
    await user.keyboard("{Escape}");
    expect(screen.getAllByText("The export archive was deleted.").length).toBeGreaterThan(0);
    expect(await screen.findByRole("button", { name: /^Exported \(archive deleted\)/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^Export archive deleted/ })).toBeInTheDocument();
  });

  it("shows a refused delete in the window", async () => {
    state.bundleExports[KEY] = { status: "COMPLETED", download_url: "/x.zip" };
    server.use(http.delete("*/lifecycle/api/v2/release_bundle/export/:name/:version", () => HttpResponse.json({ errors: [{ status: 409, message: "Archive is being downloaded" }] }, { status: 409 })));
    const user = userEvent.setup();
    const dialog = await openExport(user);
    await user.click(await within(dialog).findByRole("button", { name: "Delete archive…" }));
    await user.click(within(dialog).getByRole("button", { name: "Delete archive" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Archive is being downloaded");
  });

  it("shows a failed export with its reason and offers to export again", async () => {
    state.failingExports = [KEY];
    const user = userEvent.setup();
    const dialog = await openExport(user);
    await user.click(await within(dialog).findByRole("button", { name: "Export" }));
    expect(await within(dialog).findByText("Not enough space in the export folder")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Export again" })).toBeInTheDocument();
  });

  it("shows an error with retry when the export state does not load, and on the timeline", async () => {
    state.brokenExports = [KEY];
    const user = userEvent.setup();
    renderApp(PAGE);
    expect(await screen.findByText("The export state could not be loaded; exports are not shown.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Actions" }));
    await user.click(await screen.findByRole("menuitem", { name: "Export…" }));
    const dialog = await screen.findByRole("dialog", { name: DIALOG });
    state.brokenExports = [];
    await user.click(await within(dialog).findByRole("button", { name: "Retry" }));
    expect(await within(dialog).findByRole("button", { name: "Export" })).toBeInTheDocument();
  });

  it("disables Export for a version that is not completed", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/arsenal-release/1.1.0-rc.1?project=alpha");
    await screen.findByRole("tab", { name: "Timeline" });
    await user.click(screen.getByRole("button", { name: "Actions" }));
    expect(await screen.findByRole("menuitem", { name: "Export (version not completed)" })).toHaveAttribute("aria-disabled", "true");
  });

  it("offers no Export for a received version", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles/partner-sdk/3.1.0");
    await screen.findByRole("tab", { name: "Timeline" });
    await user.click(screen.getByRole("button", { name: "Actions" }));
    await screen.findByRole("menuitem", { name: /^Roll back/ });
    expect(screen.queryByRole("menuitem", { name: /^Export/ })).not.toBeInTheDocument();
  });
});

describe("import", () => {
  it("imports an archive for admins and links the imported version", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles?project=alpha");
    await user.click(await screen.findByRole("button", { name: "Import archive" }));
    const dialog = await screen.findByRole("dialog", { name: "Import a release bundle archive" });
    expect(within(dialog).getByText(/into project alpha/)).toBeInTheDocument();
    await user.upload(within(dialog).getByLabelText(DROP), zip("PK\u0003\u0004rest"));
    expect(await within(dialog).findByRole("link", { name: "arsenal-release 0.9.0" })).toHaveAttribute("href", "/release-bundles/arsenal-release/0.9.0?project=alpha");
    expect(within(dialog).getByText("42 files imported")).toBeInTheDocument();
    expect(state.exportCalls).toEqual(["import:8:alpha"]);
  });

  it("shows a refused archive", async () => {
    const user = userEvent.setup();
    renderApp("/release-bundles");
    await user.click(await screen.findByRole("button", { name: "Import archive" }));
    const dialog = await screen.findByRole("dialog", { name: "Import a release bundle archive" });
    await user.upload(within(dialog).getByLabelText(DROP), zip("not a zip", "broken.zip"));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("The file is not a release bundle archive");
  });

  it("hides Import from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/release-bundles");
    await screen.findByRole("button", { name: "Create release bundle" });
    expect(screen.queryByRole("button", { name: "Import archive" })).not.toBeInTheDocument();
  });
});
