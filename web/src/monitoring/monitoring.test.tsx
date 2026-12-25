import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { monitoringState } from "../mocks/monitoring";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  fileStoreUsage,
  formatPercent,
  optimisation,
  parsePercent,
  parseSize,
  repoUsageRows,
  serviceRows,
  serviceState,
  serviceSummary,
  sizeOnly,
  usageTone,
} from "./monitoringModel";

const SERVICES = "/admin/monitoring/services";
const STORAGE = "/admin/monitoring/storage";
const fail = (method: "get" | "post", path: string, status = 500, message = "Server exploded") =>
  server.use(http[method](`*${path}`, () => HttpResponse.json({ errors: [{ status, message }] }, { status })));

describe("monitoring model", () => {
  it("reads service states and builds rows, problems first", () => {
    expect(["HEALTHY", "ok", "Starting", "UNHEALTHY", "down", "", "weird"].map(serviceState)).toEqual([
      "healthy",
      "healthy",
      "starting",
      "unhealthy",
      "unhealthy",
      "unknown",
      "unknown",
    ]);
    const rows = serviceRows({
      router: { node_id: "n1", state: "HEALTHY", message: "OK" },
      services: [
        { service_id: "svc@n2", state: "UNHEALTHY", message: "db down" },
        { service_id: "plain", node_id: "n1", state: "STARTING" },
      ],
    });
    expect(rows.map((r) => [r.name, r.node, r.state, r.details])).toEqual([
      ["svc", "n2", "unhealthy", "db down"],
      ["plain", "n1", "starting", undefined],
      ["router", "n1", "healthy", undefined],
    ]);
    expect(serviceSummary(rows)).toEqual({ total: 3, healthy: 1, problems: 1, nodes: 2 });
    expect(serviceRows(undefined)).toEqual([]);
    expect(serviceRows({ router: {}, services: [{}] })[0]).toMatchObject({ name: "—", node: "", state: "unknown" });
  });

  it("parses sizes and percentages", () => {
    expect(parseSize("2.5 GB")).toBe(2.5 * 1024 ** 3);
    expect(parseSize("870 MB")).toBe(870 * 1024 ** 2);
    expect(parseSize("0 bytes")).toBe(0);
    expect(parseSize("1,024")).toBe(1024);
    expect(parseSize("3 KiB")).toBe(3072);
    expect(parseSize(42)).toBe(42);
    expect(parseSize("lots")).toBeUndefined();
    expect(parseSize("5 parsecs")).toBeUndefined();
    expect(parsePercent("3.4 MB (45.6%)")).toBe(45.6);
    expect(parsePercent("none")).toBeUndefined();
    expect(sizeOnly("3.4 MB (45.6%)")).toBe("3.4 MB");
    expect(sizeOnly("")).toBeUndefined();
    expect(formatPercent(4.56)).toBe("4.6%");
    expect(formatPercent(45.6)).toBe("46%");
    expect(formatPercent(undefined)).toBe("—");
    expect([undefined, 10, 80, 95].map(usageTone)).toEqual(["default", "success", "warning", "critical"]);
  });

  it("works out file-store usage, optimisation and per-repository shares", () => {
    expect(fileStoreUsage(undefined)).toBeUndefined();
    expect(fileStoreUsage({ fileStoreSummary: { storageType: "s3", usedSpace: "25 GB (25%)", totalSpace: "100 GB" } })).toMatchObject({ type: "s3", used: "25 GB", percent: 25 });
    expect(fileStoreUsage({ fileStoreSummary: { usedSpace: "10 GB", totalSpace: "40 GB" } })?.percent).toBe(25);
    expect(optimisation({ binariesSummary: { optimization: "12.5%" } })).toBe(12.5);
    expect(optimisation({ binariesSummary: { binariesSize: "1 GB", artifactsSize: "4 GB" } })).toBe(75);
    expect(optimisation({})).toBeUndefined();
    const rows = repoUsageRows({
      repositoriesSummaryList: [
        { repoKey: "small", usedSpace: "1 MB", packageType: "NA", repoType: "NA" },
        { repoKey: "big", usedSpace: "3 MB", packageType: "Maven", repoType: "LOCAL", percentage: "70%" },
        { repoKey: "TOTAL", usedSpace: "4 MB" },
      ],
    });
    expect(rows.map((r) => [r.key, r.type, r.packageType, r.percent])).toEqual([
      ["big", "LOCAL", "Maven", 70],
      ["small", undefined, undefined, 25],
    ]);
  });
});

describe("service status page", () => {
  it("shows the platform tiles and every service with its state", async () => {
    renderApp(SERVICES);
    expect(await screen.findByRole("heading", { name: "Service status" })).toBeInTheDocument();
    const tiles = screen.getByRole("group", { name: "Platform status" });
    await waitFor(() => expect(within(tiles).getByText("3 of 5")).toBeInTheDocument());
    expect(within(tiles).getByText("Online")).toBeInTheDocument();
    expect(within(tiles).getByText("Ready")).toBeInTheDocument();
    expect(within(tiles).getByText("1 unhealthy")).toBeInTheDocument();

    const table = screen.getByRole("table");
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(5);
    // Problems come first.
    expect(within(rows[0]).getByText("arsenal")).toBeInTheDocument();
    expect(within(rows[0]).getByText("Unhealthy")).toBeInTheDocument();
    expect(within(rows[0]).getByText("Database connection refused")).toBeInTheDocument();
    expect(within(rows[0]).getByText("http://node-b:8081")).toBeInTheDocument();
    expect(within(rows[1]).getByText("Starting")).toBeInTheDocument();
  });

  it("filters by node and keeps the filter in the URL", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(SERVICES);
    await screen.findByRole("table");
    await user.type(screen.getByPlaceholderText("Filter by service, node or URL"), "node-b");
    await waitFor(() => expect(within(screen.getByRole("table")).getAllByRole("row")).toHaveLength(3));
    expect(router.state.location.search).toBe("?q=node-b");
    expect(screen.getByText("2 of 5")).toBeInTheDocument();
  });

  it("shows unreachable and not ready when ping and readiness fail", async () => {
    monitoringState.ready = false;
    fail("get", "/artifactory/api/system/ping", 503);
    renderApp(SERVICES);
    const tiles = await screen.findByRole("group", { name: "Platform status" });
    await waitFor(() => expect(within(tiles).getByText("Unreachable")).toBeInTheDocument());
    await waitFor(() => expect(within(tiles).getByText("Not ready")).toBeInTheDocument());
  });

  it("shows the empty state when no service is reported", async () => {
    monitoringState.health = { services: [] };
    renderApp(SERVICES);
    expect(await screen.findByText("No services reported")).toBeInTheDocument();
  });

  it("shows an error with retry and reads again", async () => {
    const user = userEvent.setup();
    fail("get", "/router/api/v1/system/health");
    renderApp(SERVICES);
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Server exploded");
    server.resetHandlers();
    await user.click(within(alert).getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("table")).toBeInTheDocument();
  });

  it("refreshes on request", async () => {
    const user = userEvent.setup();
    renderApp(SERVICES);
    await screen.findByRole("table");
    monitoringState.health = { services: [{ service_id: "solo@n9", node_id: "n9", state: "HEALTHY" }] };
    await user.click(screen.getByRole("button", { name: "Refresh" }));
    expect(await screen.findByText("solo")).toBeInTheDocument();
  });

  it("is hidden and refused for non-admins", async () => {
    state.isAdmin = false;
    renderApp(SERVICES);
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Service status" })).not.toBeInTheDocument();
  });

  it("is listed in the Administration sidebar", async () => {
    renderApp(SERVICES);
    await screen.findByRole("heading", { name: "Service status" });
    const nav = screen.getByRole("navigation", { name: "Section navigation" });
    expect(within(nav).getByRole("button", { name: "Service status" })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: "Storage" })).toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(SERVICES, "nl");
    expect(await screen.findByRole("heading", { name: "Servicestatus" })).toBeInTheDocument();
    expect(await screen.findByText("Niet gezond")).toBeInTheDocument();
  });
});

describe("storage page", () => {
  it("shows the binaries summary, file store and per-repository table", async () => {
    renderApp(STORAGE);
    expect(await screen.findByRole("heading", { name: "Storage", level: 1 })).toBeInTheDocument();
    const tiles = await screen.findByRole("group", { name: "Binaries summary" });
    expect(within(tiles).getByText("12")).toBeInTheDocument();
    expect(within(tiles).getByText("5.1 MB")).toBeInTheDocument();
    expect(within(tiles).getByText("33%")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "File store" })).toBeInTheDocument();
    expect(screen.getByText("Storage type: file-system")).toBeInTheDocument();
    // File store usage plus one bar per repository holding data.
    expect(screen.getAllByRole("progressbar")).toHaveLength(4);
    expect(screen.getByText("libs-release-local · 2.5 GB")).toBeInTheDocument();

    const table = screen.getByRole("table");
    const rows = within(table).getAllByRole("row").slice(1);
    expect(within(rows[0]).getByRole("link", { name: "libs-release-local" })).toHaveAttribute("href", "/artifacts/libs-release-local");
    expect(within(rows[0]).getByText("2.5 GB")).toBeInTheDocument();
    expect(within(rows[0]).getByText("5")).toBeInTheDocument();
    expect(within(table).queryByText("TOTAL")).not.toBeInTheDocument();
  });

  it("filters repositories", async () => {
    const user = userEvent.setup();
    renderApp(STORAGE);
    await screen.findByRole("table");
    await user.type(screen.getByPlaceholderText("Filter by repository or package type"), "pypi");
    await waitFor(() => expect(within(screen.getByRole("table")).getAllByRole("row")).toHaveLength(2));
    await user.clear(screen.getByPlaceholderText("Filter by repository or package type"));
    await user.type(screen.getByPlaceholderText("Filter by repository or package type"), "zzz");
    expect(await screen.findByText("Nothing matches the filter.")).toBeInTheDocument();
  });

  it("starts a recalculation and says so", async () => {
    const user = userEvent.setup();
    renderApp(STORAGE);
    await screen.findByRole("table");
    await user.click(screen.getByRole("button", { name: "Recalculate" }));
    expect(await screen.findByText(/Recalculation started/)).toBeInTheDocument();
    expect(monitoringState.calculations).toBe(1);
  });

  it("shows a refused recalculation", async () => {
    const user = userEvent.setup();
    fail("post", "/artifactory/api/storageinfo/calculate", 409, "A calculation is already running");
    renderApp(STORAGE);
    await screen.findByRole("table");
    await user.click(screen.getByRole("button", { name: "Recalculate" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("A calculation is already running");
  });

  it("shows the empty state without repositories and without file-store figures", async () => {
    server.use(http.get("*/artifactory/api/storageinfo", () => HttpResponse.json({ binariesSummary: {}, repositoriesSummaryList: [{ repoKey: "TOTAL" }] })));
    renderApp(STORAGE);
    expect(await screen.findByText("No repositories")).toBeInTheDocument();
    expect(screen.getByText("The server did not report file-store usage.")).toBeInTheDocument();
  });

  it("shows an error with retry", async () => {
    const user = userEvent.setup();
    fail("get", "/artifactory/api/storageinfo");
    renderApp(STORAGE);
    const alert = await screen.findByRole("alert");
    server.resetHandlers();
    await user.click(within(alert).getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("table")).toBeInTheDocument();
  });

  it("says the feature is not available when the backend does not implement it (501)", async () => {
    fail("get", "/artifactory/api/storageinfo", 501, "Not implemented: /artifactory/api/storageinfo");
    renderApp(STORAGE);
    expect(await screen.findByText("Not available on this server")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry" })).not.toBeInTheDocument();
  });

  it("is refused for non-admins", async () => {
    state.isAdmin = false;
    renderApp(STORAGE);
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Recalculate" })).not.toBeInTheDocument();
  });
});
