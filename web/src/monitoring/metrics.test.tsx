import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { monitoringState } from "../mocks/monitoring";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  chartRows,
  errorTone,
  formatBytes,
  formatCount,
  formatSeconds,
  formatShare,
  hasData,
  quotaPercent,
  windowLabel,
} from "./metricsModel";

const DASHBOARD = "/admin/monitoring/dashboard";

describe("metrics model", () => {
  it("formats bytes, counts, durations and shares", () => {
    expect(formatBytes(null)).toBe("—");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(5_368_709_120)).toBe("5.0 GB");
    expect(formatCount(4821)).toBe("4,821");
    expect(formatCount(2.345)).toBe("2.3");
    expect(formatCount(undefined)).toBe("—");
    expect(formatSeconds(0.112)).toBe("112 ms");
    expect(formatSeconds(2.5)).toBe("2.50 s");
    expect(formatSeconds(null)).toBe("—");
    expect(formatShare(0)).toBe("0%");
    expect(formatShare(0.0042)).toBe("0.42%");
    expect(formatShare(0.012)).toBe("1.2%");
    expect(formatShare(0.5)).toBe("50%");
    expect(formatShare(null)).toBe("—");
  });

  it("works out the quota share, the windows and the error tone", () => {
    expect(quotaPercent({ storage_used_bytes: 5, storage_quota_bytes: 10 })).toBe(50);
    expect(quotaPercent({ storage_used_bytes: 5, storage_quota_bytes: 0 })).toBeUndefined();
    expect(quotaPercent({ storage_used_bytes: null, storage_quota_bytes: 10 })).toBeUndefined();
    expect(windowLabel(300)).toBe("5 min");
    expect(windowLabel(3600)).toBe("1 h");
    expect(windowLabel(42)).toBe("42 s");
    expect(errorTone(null)).toBe("default");
    expect(errorTone(0.001)).toBe("success");
    expect(errorTone(0.02)).toBe("warning");
    expect(errorTone(0.2)).toBe("critical");
  });

  it("turns the series into per-minute chart rows", () => {
    const rows = chartRows(
      [
        { at: 1_700_000_000, seconds: 30, requests: 50, errors_5xx: 1, errors_4xx: 2, p95_latency_seconds: 0.25, downloads: 3, uploads: 1, auth_failures: 0, storage_used_bytes: 10 },
        { at: 1_700_000_060, seconds: 60, requests: 0, errors_5xx: 0, errors_4xx: 0, p95_latency_seconds: null, downloads: 0, uploads: 0, auth_failures: 0, storage_used_bytes: null },
      ],
      "en-GB",
    );
    expect(rows[0]).toMatchObject({ requests: 100, errors5xx: 2, errors4xx: 4, p95Ms: 250, downloads: 3, storageBytes: 10 });
    expect(rows[0].time).toMatch(/^\d\d:\d\d$/);
    expect(rows[1].p95Ms).toBeNull();
    expect(hasData(rows, "requests")).toBe(true);
    expect(hasData(rows.slice(1), "requests", "p95Ms")).toBe(false);
  });
});

describe("metrics dashboard page", () => {
  it("shows the traffic, activity and capacity tiles and the charts", async () => {
    renderApp(DASHBOARD);
    expect(await screen.findByRole("heading", { name: "Dashboard", level: 1 })).toBeInTheDocument();
    const traffic = await screen.findByRole("group", { name: "Traffic" });
    expect(within(traffic).getByText("150")).toBeInTheDocument();
    expect(within(traffic).getByText("1.2%")).toBeInTheDocument();
    expect(within(traffic).getByText("112 ms")).toBeInTheDocument();
    expect(within(traffic).getAllByText("last 5 min").length).toBeGreaterThan(0);
    const activity = screen.getByRole("group", { name: "Activity" });
    expect(within(activity).getByText("1,320")).toBeInTheDocument();
    expect(within(activity).getByText("1 failed")).toBeInTheDocument();
    const capacity = screen.getByRole("group", { name: "Capacity" });
    expect(within(capacity).getByText("5.1 GB")).toBeInTheDocument();
    expect(within(capacity).getByText("51% of 10.0 GB")).toBeInTheDocument();
    expect(within(capacity).getByText("4,821")).toBeInTheDocument();
    expect(within(capacity).getByText("in 37 repositories")).toBeInTheDocument();
    expect(within(capacity).getByText("4 / 50")).toBeInTheDocument();
    expect(within(capacity).getByText("2 of 4 worker slots busy")).toBeInTheDocument();
    for (const title of ["Requests", "Latency", "Downloads and uploads", "Storage"]) {
      expect(screen.getAllByText(title, { selector: "*" }).length).toBeGreaterThan(0);
    }
    expect(screen.getByRole("link", { name: "Read more" })).toHaveAttribute("href", "/docs/administration/monitoring-and-audit");
  });

  it("says when the history is still being collected", async () => {
    monitoringState.metrics = {
      ...monitoringState.metrics,
      current: { ...monitoringState.metrics.current, rate_window_seconds: 0, requests_per_minute: null, error_rate: null, p95_latency_seconds: null, storage_quota_bytes: 0 },
      series: [],
    };
    renderApp(DASHBOARD);
    const traffic = await screen.findByRole("group", { name: "Traffic" });
    expect(within(traffic).getAllByText("collecting").length).toBe(3);
    expect(within(screen.getByRole("group", { name: "Capacity" })).getByText("no quota set")).toBeInTheDocument();
    expect(screen.getAllByText("No activity recorded yet.").length).toBe(4);
  });

  it("explains a server without a metrics recorder", async () => {
    monitoringState.metrics = { ...monitoringState.metrics, enabled: false };
    renderApp(DASHBOARD);
    expect(await screen.findByText("Metrics are not being recorded")).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Traffic" })).not.toBeInTheDocument();
  });

  it("shows an error and retries", async () => {
    const user = userEvent.setup();
    server.use(http.get("*/api/v1/admin/metrics/summary", () => HttpResponse.json({ errors: [{ status: 500, message: "Server exploded" }] }, { status: 500 })));
    renderApp(DASHBOARD);
    expect(await screen.findByText(/Server exploded/)).toBeInTheDocument();
    server.resetHandlers();
    await user.click(screen.getByRole("button", { name: /retry|try again/i }));
    expect(await screen.findByRole("group", { name: "Traffic" })).toBeInTheDocument();
  });

  it("is in the administration navigation", async () => {
    state.isAdmin = true;
    renderApp(DASHBOARD);
    await screen.findByRole("group", { name: "Traffic" });
    expect(screen.getAllByRole("link", { name: "Dashboard" }).some((a) => a.getAttribute("href") === DASHBOARD)).toBe(true);
  });
});
