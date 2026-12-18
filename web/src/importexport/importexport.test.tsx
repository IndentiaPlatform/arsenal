import { screen, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { exportTarget, isTransferTask, serverPathProblem, sortTasks, taskState, transferActive, transferRepositories } from "./model";

const PAGE = "/admin/import-export/repositories";

async function pick(user: UserEvent, name: string, option: string) {
  await user.click(await screen.findByRole("combobox", { name }));
  await user.click(await screen.findByRole("option", { name: new RegExp(`^${option}`) }));
}

describe("import and export model", () => {
  it("checks server paths", () => {
    expect(serverPathProblem("  ")).toBe("required");
    expect(serverPathProblem("data/export")).toBe("absolute");
    expect(serverPathProblem("~/export")).toBe("absolute");
    expect(serverPathProblem("/data/../etc")).toBe("parent");
    expect(serverPathProblem("C:\\exports\\..\\x")).toBe("parent");
    expect(serverPathProblem("/data/export")).toBeUndefined();
    expect(serverPathProblem("C:\\exports")).toBeUndefined();
    expect(serverPathProblem("D:/exports")).toBeUndefined();
    expect(serverPathProblem("\\\\share\\exports")).toBeUndefined();
  });

  it("shows where an export lands", () => {
    expect(exportTarget("/data/export/", "libs")).toBe("/data/export/libs");
    expect(exportTarget(" /data ", "libs")).toBe("/data/libs");
    expect(exportTarget("C:\\exports\\", "libs")).toBe("C:\\exports\\libs");
  });

  it("keeps local and federated repositories, sorted", () => {
    const r = (key: string, type: string) => ({ key, type, packageType: "Generic" });
    expect(transferRepositories([r("b", "LOCAL"), r("c", "REMOTE"), r("a", "federated"), r("d", "VIRTUAL")]).map((x) => x.key)).toEqual(["a", "b"]);
  });

  it("reads and orders tasks", () => {
    expect(["running", "scheduled", "failed", "cancelled", "stopped", "whatever"].map(taskState)).toEqual(["running", "queued", "failed", "canceled", "finished", "finished"]);
    const t = (id: string, s: string, started?: string, type = "RepositoryImportJob") => ({ id, type, state: s, started });
    expect(sortTasks([t("a", "finished", "2026-01-02"), t("b", "running", "2026-01-01"), t("c", "finished", "2026-01-03"), t("d", "scheduled")]).map((x) => x.id)).toEqual(["b", "d", "c", "a"]);
    expect(isTransferTask(t("x", "running", undefined, "GarbageCollectorJob"))).toBe(false);
    expect(isTransferTask({ ...t("x", "running", undefined, "Job"), description: "Export of libs" })).toBe(true);
    expect(transferActive([t("a", "finished")])).toBe(false);
    expect(transferActive([t("a", "running", undefined, "GarbageCollectorJob")])).toBe(false);
    expect(transferActive([t("a", "scheduled")])).toBe(true);
    expect(transferActive(undefined)).toBe(false);
  });
});

describe("repository import and export page", () => {
  it("opens from /admin/import-export and the sidebar", async () => {
    const { router } = renderApp("/admin/import-export?project=alpha");
    expect(await screen.findByRole("heading", { name: "Repository import and export", level: 1 })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(PAGE);
    expect(router.state.location.search).toBe("?project=alpha");
    expect(screen.getByRole("button", { name: "Import & export" })).toBeInTheDocument();
  });

  it("exports a repository with the chosen options", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    const form = await screen.findByRole("form", { name: "Export a repository" });
    // Nothing filled in: both fields say what is missing.
    await user.click(within(form).getByRole("button", { name: "Export" }));
    expect(within(form).getByText("Choose a repository.")).toBeInTheDocument();
    expect(within(form).getByText("Enter a folder on the server.")).toBeInTheDocument();
    expect(state.transferCalls).toEqual([]);

    // Only local and federated repositories are offered.
    await user.click(within(form).getByRole("combobox", { name: "Repository" }));
    expect(await screen.findByRole("option", { name: /^libs-federated/ })).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: /^npm-remote/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("option", { name: /^libs-virtual/ })).not.toBeInTheDocument();
    await user.click(screen.getByRole("option", { name: /^libs-release-local/ }));

    const path = within(form).getByRole("textbox", { name: "Export to folder" });
    await user.type(path, "data/export");
    expect(within(form).getByText("Use an absolute path, for example /data/export.")).toBeInTheDocument();
    await user.clear(path);
    await user.type(path, "/data/export/");
    expect(path).toHaveAccessibleDescription("The files are written to /data/export/libs-release-local.");
    await user.click(within(form).getByRole("switch", { name: "Create .m2-compatible export" }));
    await user.click(within(form).getByRole("switch", { name: "Verbose log" }));
    await user.click(within(form).getByRole("button", { name: "Export" }));

    expect(await within(form).findByText("libs-release-local exported to /data/export/libs-release-local.")).toBeInTheDocument();
    expect(state.transferCalls).toEqual(["export:libs-release-local:/data/export:metadata,m2,verbose"]);
    const log = within(form).getByRole("region", { name: "Server log" });
    expect(log).toHaveTextContent("Exported libs-release-local/README.md");
    // The new task shows in the tasks list.
    expect(await screen.findByText("Export of libs-release-local to /data/export/libs-release-local")).toBeInTheDocument();
  });

  it("shows the server's refusal of an export", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    const form = await screen.findByRole("form", { name: "Export a repository" });
    await pick(user, "Repository", "docker-local");
    await user.type(within(form).getByRole("textbox", { name: "Export to folder" }), "/readonly/x");
    await user.click(within(form).getByRole("button", { name: "Export" }));
    expect(await within(form).findByRole("alert")).toHaveTextContent("Cannot write to '/readonly/x': permission denied");
    expect(within(form).queryByRole("region", { name: "Server log" })).not.toBeInTheDocument();
  });

  it("imports a folder into every repository after confirming", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(PAGE);
    await user.click(await screen.findByRole("tab", { name: "Import" }));
    expect(router.state.location.search).toBe("?tab=import");
    const form = await screen.findByRole("form", { name: "Import into repositories" });
    const into = within(form).getByRole("combobox", { name: "Import into" });
    expect(into).toHaveValue("All repositories");
    expect(into).toHaveAccessibleDescription(/one sub-folder per repository/);

    await user.type(within(form).getByRole("textbox", { name: "Import from folder" }), "/data/../import");
    await user.click(within(form).getByRole("button", { name: "Import" }));
    expect(within(form).getByText("The path may not contain .. segments.")).toBeInTheDocument();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();

    const path = within(form).getByRole("textbox", { name: "Import from folder" });
    await user.clear(path);
    await user.type(path, "/data/import");
    await user.click(within(form).getByRole("button", { name: "Import" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Import /data/import into All repositories?" });
    // Cancel keeps everything as it was.
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(state.transferCalls).toEqual([]);

    await user.click(within(form).getByRole("button", { name: "Import" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Import" }));
    expect(await within(form).findByText("/data/import imported into All repositories.")).toBeInTheDocument();
    expect(state.transferCalls).toEqual(["import:*:/data/import:metadata=1:verbose=0"]);
  });

  it("imports into one repository and shows a missing folder", async () => {
    const user = userEvent.setup();
    renderApp(`${PAGE}?tab=import`);
    const form = await screen.findByRole("form", { name: "Import into repositories" });
    await pick(user, "Import into", "helm-local");
    expect(within(form).getByRole("combobox", { name: "Import into" })).toHaveAccessibleDescription("The folder holds the content of this repository.");
    await user.click(within(form).getByRole("switch", { name: "Include metadata" }));
    await user.click(within(form).getByRole("switch", { name: "Verbose log" }));
    const path = within(form).getByRole("textbox", { name: "Import from folder" });

    await user.type(path, "/missing/helm");
    await user.click(within(form).getByRole("button", { name: "Import" }));
    await user.click(within(await screen.findByRole("alertdialog", { name: "Import /missing/helm into helm-local?" })).getByRole("button", { name: "Import" }));
    expect(await within(form).findByRole("alert")).toHaveTextContent("Folder '/missing/helm' does not exist on the server");

    await user.clear(path);
    await user.type(path, "/data/helm");
    await user.click(within(form).getByRole("button", { name: "Import" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Import" }));
    expect(await within(form).findByText("/data/helm imported into helm-local.")).toBeInTheDocument();
    expect(within(form).getByRole("region", { name: "Server log" })).toHaveTextContent("Imported /data/helm into helm-local");
    expect(state.transferCalls).toEqual(["import:helm-local:/data/helm:metadata=0:verbose=1"]);
  });

  it("follows imports and exports in the tasks list", async () => {
    const user = userEvent.setup();
    renderApp(PAGE);
    const tasks = await screen.findByRole("region", { name: "Imports and exports on the server" });
    expect(await within(tasks).findByRole("progressbar", { name: "Import of /data/import/helm into helm-local" })).toBeInTheDocument();
    expect(within(tasks).getByText("60%")).toBeInTheDocument();
    expect(within(tasks).getByText("Running")).toBeInTheDocument();
    expect(within(tasks).queryByText("Garbage collection")).not.toBeInTheDocument();
    expect(within(tasks).getByText(/1 other background tasks are not shown/)).toBeInTheDocument();

    state.tasks[0]!.state = "finished";
    await user.click(within(tasks).getByRole("button", { name: "Refresh tasks" }));
    expect(await within(tasks).findByText("Finished")).toBeInTheDocument();
    expect(within(tasks).queryByRole("progressbar")).not.toBeInTheDocument();
  });

  it("shows empty and failing task lists", async () => {
    const user = userEvent.setup();
    server.use(http.get("*/artifactory/api/tasks", () => HttpResponse.json({ tasks: [] })));
    const first = renderApp(PAGE);
    expect(await screen.findByText("No import or export is running or was run recently.")).toBeInTheDocument();
    first.unmount();

    let fail = true;
    server.use(
      http.get("*/artifactory/api/tasks", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Tasks unavailable" }] }, { status: 500 }) : HttpResponse.json({}),
      ),
    );
    renderApp(PAGE);
    const tasks = await screen.findByRole("region", { name: "Imports and exports on the server" });
    expect(await within(tasks).findByRole("alert")).toHaveTextContent("Tasks unavailable");
    fail = false;
    await user.click(within(tasks).getByRole("button", { name: "Retry" }));
    expect(await within(tasks).findByText("No import or export is running or was run recently.")).toBeInTheDocument();
  });

  it("shows repository list loading errors and an empty scope", async () => {
    const user = userEvent.setup();
    let fail = true;
    server.use(
      http.get("*/artifactory/api/repositories", () =>
        fail ? HttpResponse.json({ errors: [{ status: 500, message: "Repositories unavailable" }] }, { status: 500 }) : HttpResponse.json([]),
      ),
    );
    renderApp(PAGE);
    expect(await screen.findByText("Repositories unavailable")).toBeInTheDocument();
    fail = false;
    await user.click(screen.getAllByRole("button", { name: "Retry" })[0]!);
    expect(await screen.findByText("There are no local or federated repositories in this scope.")).toBeInTheDocument();
  });

  it("is for administrators only", async () => {
    state.isAdmin = false;
    renderApp(PAGE);
    expect(await screen.findByText("Administrators only")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Repository import and export" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Import & export" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(`${PAGE}?tab=import`, "nl");
    expect(await screen.findByRole("heading", { name: "Repository's importeren en exporteren", level: 1 })).toBeInTheDocument();
    expect(await screen.findByRole("combobox", { name: "Importeren in" })).toHaveValue("Alle repository's");
    expect(screen.getByRole("region", { name: "Imports en exports op de server" })).toBeInTheDocument();
  });
});
