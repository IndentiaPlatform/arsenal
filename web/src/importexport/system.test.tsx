import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { maintenanceState } from "../mocks/maintenance";
import { renderApp } from "../test/render";

const PATH = "/admin/import-export/system";

describe("system import and export page", () => {
  it("exports the system to a checked folder and shows the server's log", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    expect(await screen.findByRole("heading", { level: 1, name: "System import & export" })).toBeInTheDocument();
    const form = screen.getByRole("form", { name: "Export the system" });
    await user.click(within(form).getByRole("button", { name: "Export system" }));
    expect(within(form).getByText(/Enter a folder|required/i)).toBeInTheDocument();
    await user.type(within(form).getByLabelText("Export to folder"), "relative");
    expect(within(form).getByLabelText("Export to folder")).toHaveAttribute("aria-invalid", "true");
    await user.clear(within(form).getByLabelText("Export to folder"));
    await user.type(within(form).getByLabelText("Export to folder"), "/data/export");
    await user.click(within(form).getByRole("switch", { name: "Configuration only" }));
    await user.click(within(form).getByRole("switch", { name: "Verbose log" }));
    await user.click(within(form).getByRole("button", { name: "Export system" }));
    expect(await within(form).findByText("System exported to /data/export.")).toBeInTheDocument();
    expect(within(form).getByText(/Exported security/)).toBeInTheDocument();
    expect(maintenanceState.calls).toEqual(["export:/data/export:includeMetadata,excludeContent,verbose,failOnError"]);
    // The run shows in the task list.
    expect(await screen.findByText("System export to /data/export")).toBeInTheDocument();
  });

  it("shows a refused export", async () => {
    const user = userEvent.setup();
    renderApp(PATH);
    const form = await screen.findByRole("form", { name: "Export the system" });
    await user.type(within(form).getByLabelText("Export to folder"), "/readonly/x");
    await user.click(within(form).getByRole("button", { name: "Export system" }));
    expect(await within(form).findByRole("alert")).toHaveTextContent("permission denied");
  });

  it("imports only after confirming the replacement, and shows a refusal", async () => {
    const user = userEvent.setup();
    const view = renderApp(`${PATH}?tab=import`);
    const form = await screen.findByRole("form", { name: "Import a system export" });
    expect(within(form).getByText("This replaces the current system")).toBeInTheDocument();
    await user.type(within(form).getByLabelText("Import from folder"), "/missing/export");
    await user.click(within(form).getByRole("button", { name: "Import system" }));
    let dialog = await screen.findByRole("alertdialog", { name: "Import the system from /missing/export?" });
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(maintenanceState.calls).toEqual([]);
    await user.click(within(form).getByRole("button", { name: "Import system" }));
    dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Import system" }));
    expect(await within(form).findByRole("alert")).toHaveTextContent("does not hold a system export");

    await user.clear(within(form).getByLabelText("Import from folder"));
    await user.type(within(form).getByLabelText("Import from folder"), "/data/export/20261122");
    await user.click(within(form).getByRole("button", { name: "Import system" }));
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Import system" }));
    expect(await within(form).findByText("System imported from /data/export/20261122.")).toBeInTheDocument();
    expect(maintenanceState.calls).toEqual(["import:/data/export/20261122:includeMetadata,failOnError"]);
    // Tabs keep their place in the URL.
    await user.click(screen.getByRole("tab", { name: "Export" }));
    await waitFor(() => expect(view.router.state.location.search).toBe(""));
  });

  it("says when no system transfer ran, and is hidden from non-admins", async () => {
    state.tasks = [];
    const view = renderApp(PATH);
    expect(await screen.findByText("No system import or export is running or was run recently.")).toBeInTheDocument();
    view.unmount();
    state.isAdmin = false;
    renderApp(PATH);
    await waitFor(() => expect(screen.queryByRole("heading", { level: 1, name: "System import & export" })).not.toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "Export system" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp(PATH, "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Systeemimport & -export" })).toBeInTheDocument();
  });
});
