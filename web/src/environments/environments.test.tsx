import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { environmentNames, environmentProblem, matchesEnvironment, ownEnvironments, projectPrefix, rowsOf } from "./model";

const region = (name: string) => screen.findByRole("region", { name });
const rowOf = async (list: string, name: string) => (await within(await region(list)).findByText(name, { exact: true })).closest("tr") as HTMLElement;

describe("environments model", () => {
  it("reads list answers in their shapes and keeps the server's order", () => {
    expect(environmentNames([{ name: "PROD" }, "DEV", { environment_name: " QA " }, { environmentName: "DEV" }, { name: "" }, null])).toEqual(["PROD", "DEV", "QA"]);
    expect(environmentNames({ environments: [{ name: "A" }] })).toEqual(["A"]);
    expect(environmentNames(null)).toEqual([]);
    expect(environmentNames(undefined)).toEqual([]);
    expect(environmentNames({} as never)).toEqual([]);
  });

  it("leaves global environments out of a project's own list", () => {
    expect(ownEnvironments(["DEV", "alpha-QA", "prod"], ["DEV", "PROD"])).toEqual(["alpha-QA"]);
  });

  it("checks names", () => {
    const existing = ["DEV", "PROD"];
    expect(environmentProblem("  ", existing)).toBe("required");
    expect(environmentProblem("1QA", existing)).toBe("invalid");
    expect(environmentProblem("QA env", existing)).toBe("invalid");
    expect(environmentProblem("A".repeat(33), existing)).toBe("invalid");
    expect(environmentProblem("dev", existing)).toBe("taken");
    expect(environmentProblem("QA_1-x", existing)).toBeUndefined();
    expect(environmentProblem("DEV", existing, "DEV")).toBe("unchanged");
    expect(environmentProblem("dev", existing, "DEV")).toBeUndefined();
    expect(environmentProblem("PROD", existing, "DEV")).toBe("taken");
    expect(projectPrefix("alpha")).toBe("alpha-");
  });

  it("numbers rows and searches by part of the name", () => {
    const rows = rowsOf(["DEV", "PROD"], "global");
    expect(rows).toEqual([
      { name: "DEV", scope: "global", position: 1 },
      { name: "PROD", scope: "global", position: 2 },
    ]);
    expect(rows.filter((r) => matchesEnvironment(r, " ro "))).toEqual([rows[1]]);
  });
});

describe("environments page", () => {
  it("lists global environments in order and is reachable from the sidebar", async () => {
    renderApp("/admin/environments");
    expect(await screen.findByRole("heading", { level: 1, name: "Environments" })).toBeInTheDocument();
    const list = await region("Global environments");
    const rows = within(list).getAllByRole("row").slice(1);
    expect(rows.map((r) => within(r).getAllByRole("cell")[1].textContent)).toEqual(["DEV", "STAGING", "PROD"]);
    expect(within(list).getByText("3 environment(s)")).toBeInTheDocument();
    expect(within(rows[0]).getByRole("button", { name: "Rename DEV" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Environments" })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: /Environments of project/ })).not.toBeInTheDocument();
  });

  it("creates a global environment after checking the name", async () => {
    const user = userEvent.setup();
    renderApp("/admin/environments");
    await region("Global environments");
    await user.click(screen.getByRole("button", { name: "Create environment" }));
    const dialog = await screen.findByRole("dialog", { name: "New global environment" });
    const name = within(dialog).getByRole("textbox", { name: "Name" });
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(name).toHaveAttribute("aria-invalid", "true");
    expect(within(dialog).getByText("Enter a name.")).toBeInTheDocument();
    await user.type(name, "dev");
    expect(within(dialog).getByText("An environment with this name already exists.")).toBeInTheDocument();
    await user.clear(name);
    await user.type(name, "QA");
    expect(name).not.toHaveAttribute("aria-invalid");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await screen.findByText("Environment QA was created.")).toBeInTheDocument();
    expect(state.environmentCalls).toEqual(["post:global:QA"]);
    expect(await rowOf("Global environments", "QA")).toBeInTheDocument();
  });

  it("renames, says when nothing changed and shows a refusal", async () => {
    const user = userEvent.setup();
    renderApp("/admin/environments");
    await user.click(within(await rowOf("Global environments", "STAGING")).getByRole("button", { name: "Rename STAGING" }));
    const dialog = await screen.findByRole("dialog", { name: "Rename STAGING" });
    const name = within(dialog).getByRole("textbox", { name: "New name" });
    expect(name).toHaveValue("STAGING");
    await user.click(within(dialog).getByRole("button", { name: "Rename" }));
    expect(within(dialog).getByText("The name did not change.")).toBeInTheDocument();
    expect(state.environmentCalls).toEqual([]);

    server.use(http.post("*/access/api/v1/environments/:name/rename", () => HttpResponse.json({ errors: [{ status: 409, message: "Locked by policy" }] }, { status: 409 })));
    await user.clear(name);
    await user.type(name, "UAT");
    await user.click(within(dialog).getByRole("button", { name: "Rename" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Locked by policy");
    server.resetHandlers();
    await user.click(within(dialog).getByRole("button", { name: "Rename" }));
    expect(await screen.findByText("Environment STAGING is now UAT.")).toBeInTheDocument();
    expect(state.environmentCalls).toEqual(["rename:global:STAGING:UAT"]);
    const list = await region("Global environments");
    await waitFor(() => expect(within(list).queryByText("STAGING")).not.toBeInTheDocument());
    expect(within(list).getByText("UAT")).toBeInTheDocument();
  });

  it("deletes after confirmation and keeps the dialog open on a refusal", async () => {
    const user = userEvent.setup();
    renderApp("/admin/environments");
    await user.click(within(await rowOf("Global environments", "PROD")).getByRole("button", { name: "Delete PROD" }));
    let dialog = await screen.findByRole("alertdialog", { name: "Delete environment PROD?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Environment 'PROD' is used by repositories");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));

    await user.click(within(await rowOf("Global environments", "DEV")).getByRole("button", { name: "Delete DEV" }));
    dialog = await screen.findByRole("alertdialog", { name: "Delete environment DEV?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Environment DEV was deleted.")).toBeInTheDocument();
    expect(state.environmentCalls).toEqual(["delete:global:DEV"]);
    await waitFor(() => expect(within(screen.getByRole("region", { name: "Global environments" })).queryByText("DEV")).not.toBeInTheDocument());
  });

  it("filters by name and clears the search", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/environments?q=zzz");
    expect(await screen.findByText("No matching environments")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    await waitFor(() => expect(router.state.location.search).toBe(""));
    await user.type(screen.getByLabelText("Search environments"), "pro");
    const list = await region("Global environments");
    await waitFor(() => expect(within(list).queryByText("DEV")).not.toBeInTheDocument());
    expect(within(list).getByText("PROD")).toBeInTheDocument();
  });

  it("shows a project's own environments with the project filter and keeps global ones read-only", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/admin/environments");
    await region("Global environments");
    await screen.findByRole("option", { name: "Alpha (alpha)" });
    await user.selectOptions(screen.getByRole("combobox", { name: "Show environments of" }), "alpha");
    await waitFor(() => expect(router.state.location.search).toBe("?project=alpha"));
    const own = await region("Environments of project alpha");
    expect(await within(own).findByText("alpha-QA")).toBeInTheDocument();
    expect(within(own).getByText("alpha-UAT")).toBeInTheDocument();
    const global = await region("Global environments");
    expect(within(global).queryByRole("button", { name: /Rename/ })).not.toBeInTheDocument();
    expect(within(global).getAllByText("Read-only here")).toHaveLength(3);

    await user.click(screen.getByRole("button", { name: "Create project environment" }));
    const dialog = await screen.findByRole("dialog", { name: "New environment for project alpha" });
    const name = within(dialog).getByRole("textbox", { name: "Name" });
    expect(name).toHaveValue("alpha-");
    await user.type(name, "PERF");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await screen.findByText("Environment alpha-PERF was created.")).toBeInTheDocument();

    await user.click(within(await rowOf("Environments of project alpha", "alpha-QA")).getByRole("button", { name: "Delete alpha-QA" }));
    const del = await screen.findByRole("alertdialog", { name: "Delete environment alpha-QA?" });
    expect(del).toHaveTextContent("Project alpha loses this environment.");
    await user.click(within(del).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Environment alpha-QA was deleted.")).toBeInTheDocument();
    expect(state.environmentCalls).toEqual(["post:alpha:alpha-PERF", "delete:alpha:alpha-QA"]);
  });

  it("renames a project environment and shows the server's prefix refusal", async () => {
    const user = userEvent.setup();
    renderApp("/admin/environments?project=alpha");
    await user.click(within(await rowOf("Environments of project alpha", "alpha-UAT")).getByRole("button", { name: "Rename alpha-UAT" }));
    const dialog = await screen.findByRole("dialog", { name: "Rename alpha-UAT" });
    const name = within(dialog).getByRole("textbox", { name: "New name" });
    await user.clear(name);
    await user.type(name, "UAT2");
    await user.click(within(dialog).getByRole("button", { name: "Rename" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("must start with 'alpha-'");
    await user.clear(name);
    await user.type(name, "alpha-ACC");
    await user.click(within(dialog).getByRole("button", { name: "Rename" }));
    expect(await screen.findByText("Environment alpha-UAT is now alpha-ACC.")).toBeInTheDocument();
    expect(state.environmentCalls).toEqual(["rename:alpha:alpha-UAT:alpha-ACC"]);
  });

  it("shows the empty states with a create action", async () => {
    state.environments = [];
    renderApp("/admin/environments?project=beta");
    const own = await region("Environments of project beta");
    expect(await within(own).findByText("No project environments yet")).toBeInTheDocument();
    expect(within(own).getByRole("button", { name: "Create project environment" })).toBeInTheDocument();
    const global = await region("Global environments");
    expect(await within(global).findByText("No global environments")).toBeInTheDocument();
    // Global ones are not changed from a project scope.
    expect(within(global).queryByRole("button")).not.toBeInTheDocument();
  });

  it("shows errors with retry per list", async () => {
    const user = userEvent.setup();
    state.brokenEnvironments = ["global", "alpha"];
    renderApp("/admin/environments?project=alpha");
    const global = await region("Global environments");
    expect(await within(global).findByRole("alert")).toHaveTextContent("Could not read the environments");
    const own = await region("Environments of project alpha");
    expect(await within(own).findByRole("alert")).toHaveTextContent("Could not read the environments");
    expect(screen.getByRole("button", { name: "Create project environment" })).toBeDisabled();
    state.brokenEnvironments = [];
    await user.click(within(global).getByRole("button", { name: "Retry" }));
    expect(await within(global).findByText("PROD")).toBeInTheDocument();
    await user.click(within(own).getByRole("button", { name: "Retry" }));
    expect(await within(own).findByText("alpha-QA")).toBeInTheDocument();
  });

  it("names a project list failure and still shows the current project", async () => {
    server.use(http.get("*/access/api/v1/projects", () => HttpResponse.json({ errors: [{ status: 500, message: "down" }] }, { status: 500 })));
    renderApp("/admin/environments?project=alpha");
    expect(await screen.findByText(/The project list could not be loaded/)).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Show environments of" })).toHaveValue("alpha");
  });

  it("is hidden from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/admin/environments");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("button", { name: "Create environment" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Environments" })).not.toBeInTheDocument();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/environments", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Omgevingen" })).toBeInTheDocument();
    expect(await within(await region("Globale omgevingen")).findByText("PROD")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Omgeving maken" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "DEV hernoemen" })).toBeInTheDocument();
  });
});
