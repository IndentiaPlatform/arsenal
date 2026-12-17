import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { maintenanceState } from "../mocks/maintenance";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import {
  isMaintenanceTask,
  isSystemTransferTask,
  MAINTENANCE_DEFAULTS,
  maintenanceDraft,
  maintenancePatch,
  maintenanceProblems,
  pruneActive,
  pruneState,
  readMaintenance,
} from "./model";

const PATH = "/admin/maintenance";

async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}
const form = () => screen.findByRole("form", { name: "Maintenance schedules and quota" });

describe("maintenance model", () => {
  it("reads schedules and quota from the descriptor, with defaults", () => {
    const xml = `<config xmlns="urn:x"><gcConfig><cronExp>0 0 1 * * ?</cronExp></gcConfig>
      <quotaConfig><enabled>true</enabled><diskSpaceLimitPercentage>90</diskSpaceLimitPercentage><diskSpaceWarningPercentage>70</diskSpaceWarningPercentage></quotaConfig></config>`;
    expect(readMaintenance(xml)).toEqual({
      ...MAINTENANCE_DEFAULTS,
      gcCron: "0 0 1 * * ?",
      quotaEnabled: true,
      quotaLimit: 90,
      quotaWarning: 70,
    });
    expect(readMaintenance(`<config xmlns="urn:x"/>`)).toEqual(MAINTENANCE_DEFAULTS);
    expect(readMaintenance("<nope/>")).toBeUndefined();
  });

  it("checks cron and percentages; the quota only while it is on", () => {
    const d = maintenanceDraft(MAINTENANCE_DEFAULTS);
    expect(maintenanceProblems(d)).toEqual({});
    expect(
      maintenanceProblems({
        ...d,
        gcCron: "",
        cleanupCron: "0 0 2 * *",
        quotaLimit: "x",
      }),
    ).toEqual({ gcCron: "required", cleanupCron: "cron" });
    expect(
      maintenanceProblems({
        ...d,
        quotaEnabled: true,
        quotaLimit: "101",
        quotaWarning: "0",
      }),
    ).toEqual({ quotaLimit: "percent", quotaWarning: "percent" });
    expect(
      maintenanceProblems({
        ...d,
        quotaEnabled: true,
        quotaLimit: "80",
        quotaWarning: "80",
      }),
    ).toEqual({ quotaWarning: "warningAboveLimit" });
  });

  it("patches only changed sections", () => {
    const s = MAINTENANCE_DEFAULTS;
    const d = maintenanceDraft(s);
    expect(maintenancePatch(s, d)).toBeUndefined();
    expect(
      maintenancePatch(s, {
        ...d,
        gcCron: " 0 0 3 * * ? ",
        quotaEnabled: true,
        quotaLimit: "90",
      }),
    ).toEqual({
      gcConfig: { cronExp: "0 0 3 * * ?" },
      quotaConfig: { enabled: true, diskSpaceLimitPercentage: 90 },
    });
    // Percentages typed while the quota is off do not travel.
    expect(maintenancePatch(s, { ...d, quotaLimit: "50" })).toBeUndefined();
    expect(maintenancePatch({ ...s, quotaEnabled: true }, { ...d, quotaEnabled: false })).toEqual({ quotaConfig: { enabled: false } });
  });

  it("reads prune states and spots maintenance and system transfer tasks", () => {
    expect(pruneState({ status: "RUNNING" })).toBe("running");
    expect(pruneState({ status: "done" })).toBe("finished");
    expect(pruneState({})).toBe("idle");
    expect(pruneActive("stopping")).toBe(true);
    expect(pruneActive("failed")).toBe(false);
    const task = (type: string, description = "") => ({
      id: "1",
      type,
      state: "running",
      description,
    });
    expect(isMaintenanceTask(task("GarbageCollectorJob"))).toBe(true);
    expect(isMaintenanceTask(task("BackupJob"))).toBe(true);
    expect(isMaintenanceTask(task("RepositoryImportJob"))).toBe(false);
    expect(isSystemTransferTask(task("SystemExportJob"))).toBe(true);
    expect(isSystemTransferTask(task("RepositoryExportJob"))).toBe(false);
  });
});

describe("maintenance page", () => {
  it("shows the stored schedules, quota, prune status and maintenance tasks", async () => {
    renderApp(PATH);
    expect(await screen.findByRole("heading", { level: 1, name: "Maintenance" })).toBeInTheDocument();
    await form();
    const crons = screen.getAllByLabelText("Schedule (cron)");
    expect(crons.map((c) => (c as HTMLInputElement).value)).toEqual(["0 0 /4 * * ?", "0 12 5 * * ?", "0 12 0 * * ?"]);
    expect(screen.getByText(/Every day at 05:12/)).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Enforce a storage quota" })).toBeChecked();
    expect(screen.getByLabelText("Limit (%)")).toHaveValue("95");
    expect(screen.getByLabelText("Warning (%)")).toHaveValue("85");
    expect(await screen.findByText("Not running")).toBeInTheDocument();
    expect(screen.getByText(/12 file\(s\) removed/)).toBeInTheDocument();
    // The running garbage collection task, not the repository import.
    const tasks = screen.getByRole("heading", { name: "Maintenance work on the server" }).closest("section") as HTMLElement;
    expect(await within(tasks).findByText("Garbage collection")).toBeInTheDocument();
    expect(within(tasks).queryByText(/Import of/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  });

  it("saves changed schedules and quota as one patch", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await fill(user, screen.getAllByLabelText("Schedule (cron)")[0], "0 0 3 * * ?");
    await fill(user, screen.getByLabelText("Warning (%)"), "80");
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Maintenance settings saved.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([
      {
        gcConfig: { cronExp: "0 0 3 * * ?" },
        quotaConfig: { diskSpaceWarningPercentage: 80 },
      },
    ]);
    expect(maintenanceState.gcCron).toBe("0 0 3 * * ?");
    expect(maintenanceState.quota.diskSpaceWarningPercentage).toBe(80);
  });

  it("checks fields inline, blocks the save, and keeps the draft on a refusal", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await fill(user, screen.getByLabelText("Warning (%)"), "99");
    expect(screen.getByText("The warning must be below the limit.")).toBeInTheDocument();
    await fill(user, screen.getAllByLabelText("Schedule (cron)")[2], "");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getByText("Required.")).toBeInTheDocument();
    expect(screen.getByText("2 field(s) need attention.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([]);
    await fill(user, screen.getByLabelText("Warning (%)"), "90");
    await fill(user, screen.getAllByLabelText("Schedule (cron)")[2], "0 0 1 * * ?");
    server.use(
      http.patch("*/artifactory/api/system/configuration", () =>
        HttpResponse.json({ errors: [{ status: 409, message: "Configuration locked" }] }, { status: 409 }),
      ),
    );
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Configuration locked");
    expect(screen.getByLabelText("Warning (%)")).toHaveValue("90");
    // Off: the percentages are disabled.
    await user.click(screen.getByRole("switch", { name: "Enforce a storage quota" }));
    expect(screen.getByLabelText("Limit (%)")).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    expect(screen.getByLabelText("Warning (%)")).toHaveValue("85");
  });

  it("runs garbage collection now and shows a failure", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await user.click(screen.getByRole("button", { name: "Run garbage collection now" }));
    expect(await screen.findByText("Garbage collection started")).toBeInTheDocument();
    expect(maintenanceState.calls).toEqual(["gc"]);
    maintenanceState.gcRefusal = "Garbage collection is already running";
    await user.click(screen.getByRole("button", { name: "Run garbage collection now" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Garbage collection is already running");
  });

  it("starts pruning after confirming, follows it and stops it", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await screen.findByText("Not running");
    await user.click(screen.getByRole("button", { name: "Start pruning" }));
    const dialog = await screen.findByRole("alertdialog", {
      name: "Prune unreferenced data?",
    });
    await user.click(within(dialog).getByRole("button", { name: "Start pruning" }));
    expect(await screen.findByText("Pruning started")).toBeInTheDocument();
    const status = () => screen.getByText("Status", { selector: "span" }).parentElement as HTMLElement;
    expect(await within(status()).findByText("Running")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Stop pruning" }));
    expect(await screen.findByText("Pruning stopped")).toBeInTheDocument();
    expect(await within(status()).findByText("Stopped")).toBeInTheDocument();
    expect(maintenanceState.calls).toEqual(["prune:start", "prune:stop"]);
  });

  it("optimises storage after confirming; cancel sends nothing", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await form();
    await user.click(screen.getByRole("button", { name: "Optimise storage now" }));
    await user.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", {
        name: "Cancel",
      }),
    );
    expect(maintenanceState.calls).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Optimise storage now" }));
    await user.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", {
        name: "Optimise storage now",
      }),
    );
    expect(await screen.findByText("Storage optimization scheduled")).toBeInTheDocument();
    expect(maintenanceState.calls).toEqual(["optimize"]);
  });

  it("shows errors with retry for the configuration and the prune status", async () => {
    let fail = true;
    server.use(
      http.get("*/artifactory/api/system/configuration", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Boom" }] }, { status: 500 }) : undefined,
      ),
      http.get("*/artifactory/api/system/storage/prune/status", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "No status" }] }, { status: 500 }) : undefined,
      ),
    );
    const user = userEvent.setup();
    renderApp(PATH);
    expect(await screen.findByText("Boom")).toBeInTheDocument();
    expect(await screen.findByText("No status")).toBeInTheDocument();
    fail = false;
    for (const b of screen.getAllByRole("button", { name: /retry/i })) await user.click(b);
    await form();
    expect(await screen.findByText("Not running")).toBeInTheDocument();
  });

  it("says when no maintenance work ran", async () => {
    state.tasks = [];
    renderApp(PATH);
    expect(await screen.findByText("No maintenance work is running or was run recently.")).toBeInTheDocument();
  });

  it("is in the Administration sidebar and hidden from non-admins", async () => {
    const view = renderApp(PATH);
    const nav = await screen.findByRole("navigation", {
      name: "Section navigation",
    });
    expect(within(nav).getByRole("button", { name: "Maintenance" })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: "Backups" })).toBeInTheDocument();
    expect(within(nav).getByRole("button", { name: "System import & export" })).toBeInTheDocument();
    view.unmount();
    state.isAdmin = false;
    renderApp(PATH);
    await waitFor(() => expect(screen.queryByRole("heading", { level: 1, name: "Maintenance" })).not.toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "Run garbage collection now" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Onderhoud" })).toBeInTheDocument();
    expect(
      await screen.findByRole("button", {
        name: "Garbage collection nu starten",
      }),
    ).toBeInTheDocument();
  });
});
