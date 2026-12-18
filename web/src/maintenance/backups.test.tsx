import { screen, waitFor, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { maintenanceState } from "../mocks/maintenance";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { backupDraft, backupFromDraft, backupPatch, backupProblems, readBackups, type Backup } from "./model";

const PATH = "/admin/backups";

async function fill(user: UserEvent, el: HTMLElement, text: string) {
  await user.clear(el);
  if (text) {
    await user.click(el);
    await user.paste(text);
  }
}

const B: Backup = {
  key: "b1",
  enabled: true,
  cronExp: "0 0 2 * * ?",
  dir: "/backups",
  retentionPeriodHours: 168,
  createArchive: false,
  excludedRepositories: ["c"],
  excludeNewRepositories: true,
  excludeBuilds: false,
  sendMailOnError: true,
};

describe("backups model", () => {
  it("reads backups from the descriptor", () => {
    const xml = `<config xmlns="urn:x"><backups><backup><key>b1</key><cronExp>0 0 2 * * ?</cronExp><dir>/backups</dir>
      <excludedRepositories><repositoryRef>c</repositoryRef></excludedRepositories><excludeNewRepositories>true</excludeNewRepositories></backup></backups></config>`;
    expect(readBackups(xml)).toEqual([B]);
    expect(readBackups(`<config xmlns="urn:x"/>`)).toEqual([]);
    expect(readBackups("<x/>")).toBeUndefined();
  });

  it("turns exclusions into a positive selection and back", () => {
    const keys = ["a", "b", "c"];
    const d = backupDraft(B, keys);
    expect(d).toMatchObject({ allRepositories: false, included: ["a", "b"], retentionHours: "168" });
    expect(backupFromDraft(d, keys)).toEqual(B);
    expect(backupDraft({ ...B, excludedRepositories: [], excludeNewRepositories: false }, keys)).toMatchObject({ allRepositories: true, included: [] });
    expect(backupPatch({ ...d, allRepositories: true }, keys)).toEqual({
      backups: { b1: { ...B, key: undefined, excludedRepositories: [], excludeNewRepositories: false } },
    });
  });

  it("checks key, schedule, folder, retention and selection", () => {
    const d = backupDraft(undefined, []);
    expect(backupProblems(d, [])).toEqual({ key: "required", dir: "required" });
    expect(
      backupProblems({ ...d, key: "b1", cronExp: "x", dir: "rel/path", retentionHours: "-1", allRepositories: false }, ["B1"]),
    ).toEqual({ key: "duplicate", cronExp: "invalid", dir: "absolute", retentionHours: "number", included: "none" });
    expect(backupProblems({ ...d, key: "n", dir: "/x", retentionHours: "0", createArchive: true }, [])).toEqual({ retentionHours: "archiveIncremental" });
  });
});

describe("backups page", () => {
  it("lists backups with status, schedule, folder, retention and content", async () => {
    renderApp(PATH);
    expect(await screen.findByRole("heading", { level: 1, name: "Backups" })).toBeInTheDocument();
    const table = await screen.findByRole("table");
    const daily = within(table).getByText("backup-daily").closest("tr") as HTMLElement;
    expect(daily).toHaveTextContent("Enabled");
    expect(daily).toHaveTextContent("Every day at 02:00");
    expect(daily).toHaveTextContent("/var/backups/arsenal");
    expect(daily).toHaveTextContent("168 h");
    expect(daily).toHaveTextContent("All repositories · with builds");
    const weekly = within(table).getByText("backup-weekly").closest("tr") as HTMLElement;
    expect(weekly).toHaveTextContent("Disabled");
    expect(weekly).toHaveTextContent("Incremental");
    expect(weekly).toHaveTextContent("1 repositories left out · without builds");
  });

  it("creates a backup of selected repositories", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "New backup" }));
    const dialog = await screen.findByRole("dialog", { name: "New backup" });
    await user.click(within(dialog).getByRole("button", { name: "Create backup" }));
    expect(within(dialog).getByText("Fix the marked fields first.")).toBeInTheDocument();
    expect(within(dialog).getByText("Enter a folder on the server.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([]);
    await fill(user, within(dialog).getByLabelText("Key"), "backup-libs");
    await fill(user, within(dialog).getByLabelText("Folder on the server"), "/data/backups");
    await fill(user, within(dialog).getByLabelText("Keep for (hours)"), "48");
    await user.click(within(dialog).getByRole("switch", { name: "Every repository" }));
    await user.click(within(dialog).getByRole("button", { name: "Create backup" }));
    expect(await within(dialog).findByText("Choose at least one repository, or back up every repository.")).toBeInTheDocument();
    await user.click(await within(dialog).findByRole("checkbox", { name: /libs-release-local/ }));
    expect(within(dialog).getByText(/1 repositories selected/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Create backup" }));
    expect(await screen.findByText("Backup backup-libs created.")).toBeInTheDocument();
    const patch = state.configPatches[0] as { backups: Record<string, Backup> };
    expect(patch.backups["backup-libs"]).toMatchObject({ dir: "/data/backups", retentionPeriodHours: 48, excludeNewRepositories: true });
    expect(patch.backups["backup-libs"].excludedRepositories).not.toContain("libs-release-local");
    expect(patch.backups["backup-libs"].excludedRepositories).toContain("npm-remote");
    expect(patch.backups["backup-libs"].excludedRepositories).not.toContain("libs-virtual");
    expect(maintenanceState.backups.map((b) => b.key)).toContain("backup-libs");
    expect(within(await screen.findByRole("table")).getByText("backup-libs")).toBeInTheDocument();
  });

  it("edits a backup with its key locked and keeps the draft on a refusal", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Edit backup backup-weekly" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit backup backup-weekly" });
    expect(within(dialog).getByLabelText("Key")).toHaveAttribute("readonly");
    // The selection starts from the stored exclusions: everything but npm-remote.
    expect(await within(dialog).findByRole("checkbox", { name: /npm-remote/ })).not.toBeChecked();
    expect(within(dialog).getByRole("checkbox", { name: /libs-release-local/ })).toBeChecked();
    await user.click(within(dialog).getByRole("switch", { name: "Write a zip archive" }));
    expect(within(dialog).getByText("An incremental backup (0 hours) cannot be a zip archive.")).toBeInTheDocument();
    await fill(user, within(dialog).getByLabelText("Keep for (hours)"), "24");
    server.use(http.patch("*/artifactory/api/system/configuration", () => HttpResponse.json({ errors: [{ status: 409, message: "Backups locked" }] }, { status: 409 })));
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Backups locked");
    expect(within(dialog).getByLabelText("Keep for (hours)")).toHaveValue("24");
    server.resetHandlers();
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Backup backup-weekly saved.")).toBeInTheDocument();
    expect(maintenanceState.backups.find((b) => b.key === "backup-weekly")).toMatchObject({ retentionPeriodHours: 24, createArchive: true, excludedRepositories: ["npm-remote"] });
  });

  it("deletes a backup after confirming", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Delete backup backup-daily" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete backup backup-daily?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Backup backup-daily deleted.")).toBeInTheDocument();
    expect(state.configPatches).toEqual([{ backups: { "backup-daily": null } }]);
    await waitFor(() => expect(screen.queryByText("backup-daily")).not.toBeInTheDocument());
  });

  it("runs a backup now as a system export into its folder", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Run backup backup-daily now" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Run backup backup-daily now?" });
    expect(dialog).toHaveTextContent("every repository is exported");
    await user.click(within(dialog).getByRole("button", { name: "Run now" }));
    expect(await screen.findByText("System exported to /var/backups/arsenal.")).toBeInTheDocument();
    expect(maintenanceState.calls).toEqual(["export:/var/backups/arsenal:includeMetadata,failOnError"]);
  });

  it("shows the empty state, filters, and errors with retry", async () => {
    const user = userEvent.setup();
    const view = renderApp(PATH);
    await screen.findByRole("table");
    await user.type(screen.getByPlaceholderText("Filter by key or folder"), "nas");
    await waitFor(() => expect(screen.queryByText("backup-daily")).not.toBeInTheDocument());
    expect(screen.getByText("backup-weekly")).toBeInTheDocument();
    expect(view.router.state.location.search).toBe("?q=nas");
    view.unmount();

    maintenanceState.backups = [];
    const empty = renderApp(PATH);
    expect(await screen.findByText("No backups")).toBeInTheDocument();
    empty.unmount();

    let fail = true;
    server.use(http.get("*/artifactory/api/system/configuration", () => (fail ? HttpResponse.json({ errors: [{ status: 500, message: "Boom" }] }, { status: 500 }) : undefined)));
    renderApp(PATH);
    expect(await screen.findByText("Boom")).toBeInTheDocument();
    fail = false;
    await user.click(screen.getByRole("button", { name: /retry/i }));
    expect(await screen.findByText("No backups")).toBeInTheDocument();
  });

  it("is hidden from non-admins and speaks Dutch", async () => {
    state.isAdmin = false;
    const view = renderApp(PATH);
    await waitFor(() => expect(screen.queryByRole("heading", { level: 1, name: "Backups" })).not.toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "New backup" })).not.toBeInTheDocument();
    view.unmount();
    state.isAdmin = true;
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Back-ups" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Nieuwe back-up" })).toBeInTheDocument();
  });
});
