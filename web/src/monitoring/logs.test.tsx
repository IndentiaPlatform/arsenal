import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { state } from "../mocks/handlers";
import { appendMockLog, logState } from "../mocks/logs";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  appendLog,
  bundleFileName,
  bundleProblems,
  bundleRequest,
  bundleState,
  EMPTY_LOG,
  initialRefresh,
  logDownloadName,
  logFiles,
  newBundleDraft,
  sortBundles,
} from "./logsModel";

const LOGS = "/admin/monitoring/logs";
const SUPPORT = "/admin/monitoring/support";
const logRegion = (file = "arsenal-service.log") => screen.findByRole("region", { name: `Content of ${file}` });

describe("logs model", () => {
  it("appends reads, starts over after a rotation and keeps the last lines", () => {
    const a = appendLog(EMPTY_LOG, { fileSize: 6, logContent: "a\nb\nc\n" });
    expect(a).toEqual({ text: "a\nb\nc\n", size: 6, trimmed: false });
    const b = appendLog(a, { fileSize: 8, logContent: "d\n" });
    expect(b.text).toBe("a\nb\nc\nd\n");
    expect(appendLog(b, { fileSize: 2, logContent: "x\n" })).toEqual({ text: "x\n", size: 2, trimmed: false });
    expect(appendLog(b, { fileSize: 12, logContent: "e\nf\n" }, 3)).toEqual({ text: "d\ne\nf\n", size: 12, trimmed: true });
    expect(appendLog({ text: "a", size: 1, trimmed: false }, { fileSize: 3, logContent: "b" }).text).toBe("a\nb");
    expect(appendLog(a, undefined)).toEqual(a);
  });

  it("reads the config and names downloads", () => {
    expect(initialRefresh(undefined)).toBe(10);
    expect(initialRefresh({ refreshRateSecs: 7 })).toBe(5);
    expect(initialRefresh({ refreshRateSecs: 300 })).toBe(60);
    expect(initialRefresh({ refreshRateSecs: 0 })).toBe(10);
    expect(logFiles({ logs: ["a.log", " ", "a.log", "b.log"] })).toEqual(["a.log", "b.log"]);
    expect(logDownloadName("arsenal-service.log")).toBe("arsenal-service.log");
    expect(logDownloadName("audit", "node a")).toBe("audit-node_a.log");
  });

  it("checks a new bundle and builds its request", () => {
    const today = new Date(2026, 10, 22);
    const d = newBundleDraft(today);
    expect(d).toMatchObject({ from: "2026-11-15", to: "2026-11-22", logs: true });
    expect(bundleProblems(d, [], today)).toEqual({ name: "required" });
    expect(bundleProblems({ ...d, name: "x".repeat(65), description: "y".repeat(257) }, [], today)).toEqual({ name: "tooLong", description: "tooLong" });
    expect(bundleProblems({ ...d, name: "a" }, ["a"], today)).toEqual({ name: "taken" });
    expect(bundleProblems({ ...d, name: "a", from: "2026-11-23", to: "2026-11-20" }, [], today)).toEqual({ dates: "order" });
    expect(bundleProblems({ ...d, name: "a", to: "2026-11-30" }, [], today)).toEqual({ dates: "future" });
    expect(bundleProblems({ ...d, name: "a", from: "" }, [], today)).toEqual({ dates: "required" });
    expect(bundleProblems({ ...d, name: "a", from: "", logs: false, configuration: false, system: false, threadDump: false }, [], today)).toEqual({ contents: "nothing" });
    expect(bundleRequest({ ...d, name: " n ", description: " ", threadDump: false })).toEqual({
      name: "n",
      parameters: { configuration: true, system: true, logs: { include: true, start_date: "2026-11-15", end_date: "2026-11-22" }, thread_dump: { count: 0, interval: 0 } },
    });
    expect(bundleRequest({ ...d, name: "n", description: "d", logs: false }).parameters.logs).toEqual({ include: false });
  });

  it("sorts bundles and reads their state", () => {
    const list = sortBundles([{ id: "b", created: "2026-01-01T00:00:00Z" }, { id: "c" }, { id: "a", created: "2026-02-01T00:00:00Z" }]);
    expect(list.map((b) => b.id)).toEqual(["a", "b", "c"]);
    expect(["", "success", "in progress", "FAILED", "odd"].map((status) => bundleState({ id: "x", status }))).toEqual(["ready", "ready", "running", "failed", "unknown"]);
    expect(bundleFileName({ id: "sb-1", name: "my bundle" })).toBe("my_bundle.zip");
    expect(bundleFileName({ id: "sb-1" })).toBe("sb-1.zip");
  });
});

describe("system logs page", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("tails the service log of the first node, follows new lines and switches file and node", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(LOGS);
    expect(await screen.findByRole("heading", { name: "System logs" })).toBeInTheDocument();
    const region = await logRegion();
    expect(region).toHaveAttribute("tabindex", "0");
    expect(within(region).getByText(/Disk usage above 80%/)).toBeInTheDocument();
    expect(screen.getByLabelText("Log file")).toHaveValue("arsenal-service.log");
    expect(screen.getByLabelText("Node")).toHaveValue("node-a");
    expect(screen.getByText(/4 lines/)).toBeInTheDocument();

    appendMockLog("node-a", "arsenal-service.log", "2026-11-22T09:00:00.000Z [ERROR] Upstream timed out\n");
    await user.click(screen.getByRole("button", { name: "Refresh now" }));
    expect(await within(region).findByText(/Upstream timed out/)).toBeInTheDocument();
    expect(screen.getByText(/5 lines/)).toBeInTheDocument();
    // The second read asks only for what was written since the first.
    expect(logState.reads.at(-1)).toMatch(/^node-a:arsenal-service.log@[1-9]\d*$/);

    await user.selectOptions(screen.getByLabelText("Log file"), "arsenal-audit.log");
    expect(await screen.findByText("This log file is empty.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Download" })).toBeDisabled();
    expect(router.state.location.search).toContain("file=arsenal-audit.log");

    await user.selectOptions(screen.getByLabelText("Log file"), "arsenal-service.log");
    await user.selectOptions(screen.getByLabelText("Node"), "node-b");
    expect(await screen.findByText(/Second node ready/)).toBeInTheDocument();
    expect(router.state.location.search).toContain("node=node-b");
  });

  it("refreshes on the chosen interval and stops while paused", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    renderApp(LOGS);
    await logRegion();
    await user.selectOptions(screen.getByLabelText("Refresh every"), "5");
    appendMockLog("node-a", "arsenal-service.log", "tick one\n");
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(await screen.findByText(/tick one/)).toBeInTheDocument();

    const pause = screen.getByRole("button", { name: "Pause" });
    await user.click(pause);
    expect(pause).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText(/Paused, last read/)).toBeInTheDocument();
    const reads = logState.reads.length;
    appendMockLog("node-a", "arsenal-service.log", "tick two\n");
    await act(() => vi.advanceTimersByTimeAsync(20_000));
    expect(logState.reads.length).toBe(reads);
    expect(screen.queryByText(/tick two/)).not.toBeInTheDocument();

    await user.click(pause);
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(await screen.findByText(/tick two/)).toBeInTheDocument();
  });

  it("downloads what was read", async () => {
    const user = userEvent.setup();
    Object.assign(URL, { createObjectURL: vi.fn(() => "blob:mock"), revokeObjectURL: vi.fn() });
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    renderApp(`${LOGS}?node=node-b&file=arsenal-access.log`);
    await logRegion("arsenal-access.log");
    await user.click(screen.getByRole("button", { name: "Download" }));
    expect(URL.createObjectURL).toHaveBeenCalled();
    expect((click.mock.instances[0] as unknown as HTMLAnchorElement).download).toBe("arsenal-access-node-b.log");
  });

  it("keeps the content when a later read fails, and retries a failed first read", async () => {
    const user = userEvent.setup();
    renderApp(LOGS);
    const region = await logRegion();
    server.use(http.get("*/artifactory/api/system/logs/data", () => HttpResponse.json({ errors: [{ status: 500, message: "log reader down" }] }, { status: 500 })));
    await user.click(screen.getByRole("button", { name: "Refresh now" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The log could not be read: log reader down");
    expect(within(region).getByText(/Disk usage/)).toBeInTheDocument();
    server.resetHandlers();
    await user.click(screen.getByRole("button", { name: "Refresh now" }));
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());

    // A failing first read shows the error with a retry.
    server.use(http.get("*/artifactory/api/system/logs/data", () => HttpResponse.json({ errors: [{ status: 500, message: "log reader down" }] }, { status: 500 }), { once: true }));
    await user.selectOptions(screen.getByLabelText("Log file"), "arsenal-request.log");
    expect(await screen.findByText("log reader down")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText(/GET \/artifactory\/api\/repositories/)).toBeInTheDocument();
  });

  it("shows loading, config errors with retry and the no-files state", async () => {
    const user = userEvent.setup();
    server.use(http.get("*/artifactory/api/system/logs/config", () => HttpResponse.json({ errors: [{ status: 500, message: "config down" }] }, { status: 500 }), { once: true }));
    renderApp(LOGS);
    expect(screen.getByText("Loading…")).toBeInTheDocument();
    expect(await screen.findByText("config down")).toBeInTheDocument();
    server.use(http.get("*/artifactory/api/system/logs/config", () => HttpResponse.json({ logs: [], nodes: ["only"] })));
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No log files")).toBeInTheDocument();
  });

  it("names the only node instead of offering a choice", async () => {
    logState.nodes = ["node-a"];
    renderApp(LOGS);
    await logRegion();
    expect(screen.queryByLabelText("Node")).not.toBeInTheDocument();
    expect(screen.getByText("Node: node-a")).toBeInTheDocument();
  });

  it("is hidden from non-admins", async () => {
    state.isAdmin = false;
    renderApp(LOGS);
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByLabelText("Log file")).not.toBeInTheDocument();
    expect(logState.reads).toEqual([]);
  });

  it("speaks Dutch", async () => {
    renderApp(LOGS, "nl");
    expect(await screen.findByRole("heading", { name: "Systeemlogs" })).toBeInTheDocument();
    expect(await screen.findByRole("region", { name: "Inhoud van arsenal-service.log" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Nu verversen" })).toBeInTheDocument();
  });
});

describe("support bundles page", () => {
  afterEach(() => vi.restoreAllMocks());
  beforeEach(() => {
    Object.assign(URL, { createObjectURL: vi.fn(() => "blob:mock"), revokeObjectURL: vi.fn() });
  });

  it("lists bundles newest first, creates one and deletes one", async () => {
    const user = userEvent.setup();
    renderApp(SUPPORT);
    expect(await screen.findByRole("heading", { name: "Support bundles" })).toBeInTheDocument();
    const table = await screen.findByRole("table");
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows[0]).toHaveTextContent("upgrade-check");
    expect(rows[0]).toHaveTextContent("Before the 1.2 upgrade");
    expect(rows[0]).toHaveTextContent("Ready");
    expect(rows[1]).toHaveTextContent("slow-downloads");

    await user.click(screen.getByRole("button", { name: "New support bundle" }));
    const dialog = await screen.findByRole("dialog", { name: "New support bundle" });
    await user.click(within(dialog).getByRole("button", { name: "Create bundle" }));
    expect(within(dialog).getByText("Enter a name.")).toBeInTheDocument();
    await user.type(within(dialog).getByLabelText("Name"), "upgrade-check");
    expect(within(dialog).getByText("A support bundle with this name already exists.")).toBeInTheDocument();
    await user.clear(within(dialog).getByLabelText("Name"));
    await user.type(within(dialog).getByLabelText("Name"), "after-crash");
    await user.type(within(dialog).getByLabelText("Description"), "Node a restarted");
    const from = within(dialog).getByLabelText("Logs from");
    await user.clear(from);
    await user.type(from, "2026-11-20");
    await user.click(within(dialog).getByRole("checkbox", { name: /Thread dump/ }));
    await user.click(within(dialog).getByRole("button", { name: "Create bundle" }));

    expect(await screen.findByText("Support bundle after-crash created.")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(logState.created[0]).toMatchObject({
      name: "after-crash",
      description: "Node a restarted",
      parameters: { configuration: true, system: true, logs: { include: true, start_date: "2026-11-20" }, thread_dump: { count: 0, interval: 0 } },
    });
    expect(await screen.findByText("after-crash")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Delete slow-downloads" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Delete support bundle slow-downloads?" });
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Support bundle slow-downloads deleted.")).toBeInTheDocument();
    expect(logState.deleted).toEqual(["sb-20261101"]);
    await waitFor(() => expect(screen.queryByText("slow-downloads")).not.toBeInTheDocument());
  });

  it("checks contents and dates, and keeps the draft on a refusal", async () => {
    const user = userEvent.setup();
    renderApp(SUPPORT);
    await user.click(await screen.findByRole("button", { name: "New support bundle" }));
    const dialog = await screen.findByRole("dialog", { name: "New support bundle" });
    await user.type(within(dialog).getByLabelText("Name"), "x");
    const to = within(dialog).getByLabelText("Logs up to");
    await user.clear(to);
    await user.type(to, "2000-01-01");
    expect(within(dialog).getByText("The start date must not be after the end date.")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("checkbox", { name: /Logs/ }));
    expect(within(dialog).queryByLabelText("Logs up to")).not.toBeInTheDocument();
    for (const name of [/Configuration/, /System information/, /Thread dump/]) await user.click(within(dialog).getByRole("checkbox", { name }));
    await user.click(within(dialog).getByRole("button", { name: "Create bundle" }));
    expect(within(dialog).getByText("Include at least one item.")).toBeInTheDocument();
    expect(logState.created).toEqual([]);

    await user.click(within(dialog).getByRole("checkbox", { name: /Configuration/ }));
    server.use(http.post("*/artifactory/api/system/support/bundle", () => HttpResponse.json({ errors: [{ status: 507, message: "Not enough disk space" }] }, { status: 507 })));
    await user.click(within(dialog).getByRole("button", { name: "Create bundle" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Not enough disk space");
    expect(within(dialog).getByLabelText("Name")).toHaveValue("x");
  });

  it("downloads an archive and shows a failed download", async () => {
    const user = userEvent.setup();
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    renderApp(SUPPORT);
    await user.click(await screen.findByRole("button", { name: "Download upgrade-check" }));
    await waitFor(() => expect(URL.createObjectURL).toHaveBeenCalled());
    expect((click.mock.instances[0] as unknown as HTMLAnchorElement).download).toBe("upgrade-check.zip");

    server.use(http.get("*/artifactory/api/system/support/bundle/:id/archive", () => HttpResponse.json({ errors: [{ status: 404, message: "Archive gone" }] }, { status: 404 })));
    await user.click(screen.getByRole("button", { name: "Download slow-downloads" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("slow-downloads could not be downloaded: Archive gone");
  });

  it("shows a refused delete in the confirmation", async () => {
    const user = userEvent.setup();
    server.use(http.delete("*/artifactory/api/system/support/bundle/:id", () => HttpResponse.json({ errors: [{ status: 409, message: "Bundle is being written" }] }, { status: 409 })));
    renderApp(SUPPORT);
    await user.click(await screen.findByRole("button", { name: "Delete upgrade-check" }));
    const confirm = await screen.findByRole("alertdialog");
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    expect(await within(confirm).findByRole("alert")).toHaveTextContent("Bundle is being written");
  });

  it("shows bundles being created without a download", async () => {
    logState.bundles = [{ id: "sb-run", name: "running-one", created: "2026-11-22T08:00:00Z", status: "in progress" }];
    renderApp(SUPPORT);
    expect(await screen.findByText("Being created")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Download running-one" })).toBeDisabled();
  });

  it("shows loading, the empty state and errors with retry", async () => {
    const user = userEvent.setup();
    logState.bundles = [];
    server.use(http.get("*/artifactory/api/system/support/bundles", () => HttpResponse.json({ errors: [{ status: 500, message: "bundles down" }] }, { status: 500 }), { once: true }));
    renderApp(SUPPORT);
    expect(screen.getByText("Loading…")).toBeInTheDocument();
    expect(await screen.findByText("bundles down")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No support bundles")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "New support bundle" }));
    expect(await screen.findByRole("dialog", { name: "New support bundle" })).toBeInTheDocument();
  });

  it("is hidden from non-admins, and both pages are in the admin navigation", async () => {
    state.isAdmin = false;
    renderApp(SUPPORT);
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "New support bundle" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(SUPPORT, "nl");
    expect(await screen.findByRole("heading", { name: "Supportbundels" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "upgrade-check downloaden" })).toBeInTheDocument();
  });
});
