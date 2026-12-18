import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { state } from "../mocks/handlers";
import { server } from "../mocks/server";
import { renderApp } from "../test/render";
import { attachable, moveStage, promoteStages, releaseStageOf, repositoryKeys, sameOrder, stageProblem, stageRows } from "./model";

const stagesRegion = () => screen.findByRole("region", { name: "Stages" });
/** The stages table row whose Name cell is `name` (the Environment cell repeats it). */
const findRow = (region: HTMLElement, name: string) =>
  within(region)
    .queryAllByRole("row")
    .find((r) => (within(r).queryAllByRole("cell")[0]?.firstElementChild?.firstChild?.textContent ?? "") === name);
const rowOf = async (name: string) => {
  const region = await stagesRegion();
  return waitFor(() => {
    const row = findRow(region, name);
    if (!row) throw new Error(`No stage row ${name}`);
    return row;
  });
};
const orderList = () => screen.findByRole("list", { name: "Stages in order" });
const orderNames = async () => within(await orderList()).getAllByRole("listitem").map((li) => li.getAttribute("aria-label"));

describe("stages and lifecycle model", () => {
  it("reads the lifecycle without the release stage", () => {
    const answer = { categories: [{ category: "code", stages: ["PR"] }, { category: "promote", stages: ["DEV", { name: "QA" }, "PROD"] }] };
    expect(promoteStages(answer)).toEqual(["DEV", "QA"]);
    expect(releaseStageOf(answer)).toBe("PROD");
    expect(promoteStages({ promote_stages: ["DEV"], release_stage: "LIVE" })).toEqual(["DEV"]);
    expect(releaseStageOf({ release_stage: "LIVE" })).toBe("LIVE");
    expect(promoteStages(undefined)).toEqual([]);
  });

  it("builds stage rows: promote first, scope, environment, attached and reserved", () => {
    const rows = stageRows(
      [
        { name: "PR", scope: "global", category: "code" },
        { name: "QA", scope: "global", category: "promote", repositories: ["a", ""], environment: "QA-ENV" },
        { name: "alpha-UAT", project_key: "alpha" },
        { name: "PROD", scope: "global" },
        { name: "QA", scope: "global" },
      ],
      ["QA", "PROD"],
    );
    expect(rows.map((r) => r.name)).toEqual(["alpha-UAT", "PROD", "QA", "PR"]);
    expect(rows[0]).toMatchObject({ scope: "project", project: "alpha", category: "promote", environment: "alpha-UAT", attached: false });
    expect(rows[1]).toMatchObject({ reserved: true, attached: true });
    expect(rows[2]).toMatchObject({ repositories: ["a"], environment: "QA-ENV", attached: true });
    expect(rows[3]).toMatchObject({ category: "code", environment: undefined });
  });

  it("checks new stage names", () => {
    const existing = ["DEV", "alpha-UAT"];
    expect(stageProblem(" ", existing)).toBe("required");
    expect(stageProblem("1QA", existing)).toBe("invalid");
    expect(stageProblem("Q A", existing)).toBe("invalid");
    expect(stageProblem("A".repeat(33), existing)).toBe("invalid");
    expect(stageProblem("prod", existing)).toBe("reserved");
    expect(stageProblem("dev", existing)).toBe("taken");
    expect(stageProblem("QA", existing)).toBeUndefined();
    expect(stageProblem("UAT", existing, "alpha")).toBe("prefix");
    expect(stageProblem("alpha-", existing, "alpha")).toBe("prefix");
    expect(stageProblem("alpha-uat", existing, "alpha")).toBe("taken");
    expect(stageProblem("alpha-PERF2", existing, "alpha")).toBeUndefined();
  });

  it("moves, compares and lists attachable stages", () => {
    expect(moveStage(["A", "B", "C"], 1, -1)).toEqual(["B", "A", "C"]);
    expect(moveStage(["A", "B", "C"], 1, 1)).toEqual(["A", "C", "B"]);
    expect(moveStage(["A", "B"], 0, -1)).toEqual(["A", "B"]);
    expect(moveStage(["A", "B"], 1, 1)).toEqual(["A", "B"]);
    expect(sameOrder(["A", "B"], ["A", "B"])).toBe(true);
    expect(sameOrder(["A", "B"], ["B", "A"])).toBe(false);
    expect(sameOrder(["A"], ["A", "B"])).toBe(false);
    const rows = stageRows([{ name: "PR", category: "code" }, { name: "DEV" }, { name: "QA" }, { name: "PROD" }], []);
    expect(attachable(rows, ["dev"])).toEqual(["QA"]);
    expect(repositoryKeys([" a ", "a", "", "b"])).toEqual(["a", "b"]);
  });
});

describe("stages and lifecycle page", () => {
  it("lists the global stages and the global lifecycle", async () => {
    renderApp("/admin/lifecycle");
    expect(await screen.findByRole("heading", { level: 1, name: "Stages & Lifecycle" })).toBeInTheDocument();
    const region = await stagesRegion();
    await rowOf("SANDBOX");
    expect(within(region).getByText("5 stage(s)")).toBeInTheDocument();
    expect(findRow(region, "alpha-UAT")).toBeUndefined();
    const dev = await rowOf("DEV");
    expect(within(dev).getByText("libs-release-local")).toBeInTheDocument();
    expect(within(dev).getByText("In lifecycle")).toBeInTheDocument();
    expect(within(await rowOf("SANDBOX")).getByText("Not attached")).toBeInTheDocument();
    const prod = await rowOf("PROD");
    expect(within(prod).getByText("Reserved")).toBeInTheDocument();
    expect(within(prod).queryByRole("button")).not.toBeInTheDocument();
    expect(within(await rowOf("PR")).getByText("Code")).toBeInTheDocument();
    expect(await orderNames()).toEqual(["1. DEV", "2. QA", "3. PROD"]);
    expect(screen.getByRole("heading", { level: 2, name: "Global lifecycle" })).toBeInTheDocument();
  });

  it("is hidden from non-admins", async () => {
    state.isAdmin = false;
    renderApp("/admin/lifecycle");
    expect(await screen.findByRole("alert")).toHaveTextContent("Administrators only");
    expect(screen.queryByRole("region", { name: "Stages" })).not.toBeInTheDocument();
  });

  it("shows a project's stages, global ones read-only, and the project lifecycle", async () => {
    renderApp("/admin/lifecycle?project=alpha");
    expect(await screen.findByRole("heading", { level: 2, name: "Lifecycle of project alpha" })).toBeInTheDocument();
    const uat = await rowOf("alpha-UAT");
    expect(within(uat).getByRole("button", { name: "Edit alpha-UAT" })).toBeInTheDocument();
    expect(within(await rowOf("DEV")).getByText("Global (read-only here)")).toBeInTheDocument();
    expect(await orderNames()).toEqual(["1. DEV", "2. QA", "3. alpha-UAT", "4. PROD"]);
    expect(screen.getByRole("button", { name: "Create project stage" })).toBeInTheDocument();
  });

  it("creates a global stage after checking the name", async () => {
    const user = userEvent.setup();
    renderApp("/admin/lifecycle");
    await rowOf("DEV");
    await user.click(screen.getByRole("button", { name: "Create stage" }));
    const dialog = await screen.findByRole("dialog", { name: "New global stage" });
    const name = within(dialog).getByRole("textbox", { name: "Name" });
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(name).toHaveAttribute("aria-invalid", "true");
    expect(name).toHaveFocus();
    expect(within(dialog).getByText("Enter a name.")).toBeInTheDocument();
    await user.type(name, "prod");
    expect(within(dialog).getByText("PROD is the reserved release stage.")).toBeInTheDocument();
    await user.clear(name);
    await user.type(name, "STAGING");
    expect(name).not.toHaveAttribute("aria-invalid");
    await user.click(within(dialog).getByRole("radio", { name: "Code" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Repositories" }), "docker-local{Enter}");
    expect(within(dialog).getByRole("list", { name: "Repositories" })).toHaveTextContent("docker-local");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await screen.findByText("Stage STAGING was created.")).toBeInTheDocument();
    expect(state.stageCalls).toEqual(["post:global:STAGING:code"]);
    expect(within(await rowOf("STAGING")).getByText("docker-local")).toBeInTheDocument();
  });

  it("creates a project stage with the project prefix and shows refusals in the dialog", async () => {
    const user = userEvent.setup();
    server.use(http.post("*/access/api/v2/stages", () => HttpResponse.json({ errors: [{ status: 403, message: "Not allowed to create stages" }] }, { status: 403 })));
    renderApp("/admin/lifecycle?project=alpha");
    await rowOf("alpha-UAT");
    await user.click(screen.getByRole("button", { name: "Create project stage" }));
    const dialog = await screen.findByRole("dialog", { name: "New stage for project alpha" });
    const name = within(dialog).getByRole("textbox", { name: "Name" });
    expect(name).toHaveValue("alpha-");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(within(dialog).getByText("A stage of this project starts with alpha- followed by a name.")).toBeInTheDocument();
    await user.type(name, "SEC");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Not allowed to create stages");
    expect(screen.getByRole("dialog", { name: "New stage for project alpha" })).toBeInTheDocument();
  });

  it("edits the repositories of a stage, read fresh from the server", async () => {
    const user = userEvent.setup();
    renderApp("/admin/lifecycle");
    await user.click(within(await rowOf("DEV")).getByRole("button", { name: "Edit DEV" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit stage DEV" });
    expect(await within(dialog).findByRole("textbox", { name: "Name" })).toHaveAttribute("readonly");
    await user.click(within(dialog).getByRole("button", { name: "Remove docker-local" }));
    await user.type(within(dialog).getByRole("textbox", { name: "Repositories" }), "nope-local{Enter}");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Repository nope-local does not exist");
    await user.click(within(dialog).getByRole("button", { name: "Remove nope-local" }));
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Stage DEV was saved.")).toBeInTheDocument();
    expect(state.stageCalls).toEqual(["patch:DEV:libs-release-local"]);
    await waitFor(async () => expect(within(await rowOf("DEV")).queryByText("docker-local")).not.toBeInTheDocument());
  });

  it("shows an error with retry when a stage cannot be read for editing", async () => {
    const user = userEvent.setup();
    state.brokenStages = ["stage:QA"];
    renderApp("/admin/lifecycle");
    await user.click(within(await rowOf("QA")).getByRole("button", { name: "Edit QA" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit stage QA" });
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Stage unavailable");
    state.brokenStages = [];
    await user.click(within(dialog).getByRole("button", { name: "Retry" }));
    expect(await within(dialog).findByRole("textbox", { name: "Name" })).toHaveValue("QA");
  });

  it("deletes a stage that is not in a lifecycle and shows the refusal for one that is", async () => {
    const user = userEvent.setup();
    renderApp("/admin/lifecycle");
    await user.click(within(await rowOf("QA")).getByRole("button", { name: "Delete QA" }));
    let dialog = await screen.findByRole("alertdialog", { name: "Delete stage QA?" });
    expect(dialog).toHaveTextContent("Detach it from the lifecycle first");
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Stage QA is in the lifecycle");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await user.click(within(await rowOf("SANDBOX")).getByRole("button", { name: "Delete SANDBOX" }));
    dialog = await screen.findByRole("alertdialog", { name: "Delete stage SANDBOX?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Stage SANDBOX was deleted.")).toBeInTheDocument();
    expect(state.stageCalls).toEqual(["delete:SANDBOX"]);
    const region = await stagesRegion();
    await waitFor(() => expect(findRow(region, "SANDBOX")).toBeUndefined());
  });

  it("edits the lifecycle by keyboard: move, detach, attach, save", async () => {
    const user = userEvent.setup();
    renderApp("/admin/lifecycle");
    await rowOf("SANDBOX");
    await user.click(await screen.findByRole("button", { name: "Edit lifecycle" }));
    const list = await orderList();
    expect(within(list).queryByRole("button", { name: /PROD/ })).not.toBeInTheDocument();
    expect(within(list).getByRole("button", { name: "Move DEV up" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    within(list).getByRole("button", { name: "Move QA up" }).focus();
    await user.keyboard("{Enter}");
    expect(await orderNames()).toEqual(["1. QA", "2. DEV", "3. PROD"]);
    // QA is first now: its Move up is disabled, so focus moves to Move down.
    expect(within(list).getByRole("button", { name: "Move QA down" })).toHaveFocus();
    await user.click(within(list).getByRole("button", { name: "Detach DEV" }));
    expect(await orderNames()).toEqual(["1. QA", "2. PROD"]);
    const attach = screen.getByRole("combobox", { name: "Stage to attach" });
    expect(attach).toHaveFocus();
    expect(within(attach).getAllByRole("option").map((o) => o.textContent)).toEqual(["DEV", "SANDBOX"]);
    await user.selectOptions(attach, "SANDBOX");
    await user.click(screen.getByRole("button", { name: "Attach" }));
    expect(await orderNames()).toEqual(["1. QA", "2. SANDBOX", "3. PROD"]);
    expect(within(list).getByRole("button", { name: "Detach SANDBOX" })).toHaveFocus();
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("The lifecycle was saved.")).toBeInTheDocument();
    expect(state.stageCalls).toEqual(["lifecycle:global:QA,SANDBOX"]);
    expect(await orderNames()).toEqual(["1. QA", "2. SANDBOX", "3. PROD"]);
    expect(screen.queryByRole("button", { name: "Save" })).not.toBeInTheDocument();
    await waitFor(async () => expect(within(await rowOf("SANDBOX")).getByText("In lifecycle")).toBeInTheDocument());
  });

  it("cancels lifecycle edits and keeps a refused save in the editor", async () => {
    const user = userEvent.setup();
    state.brokenStages = ["patch-lifecycle"];
    renderApp("/admin/lifecycle?project=alpha");
    await rowOf("alpha-PERF");
    await user.click(await screen.findByRole("button", { name: "Edit lifecycle" }));
    await user.click(screen.getByRole("button", { name: "Attach" }));
    expect(await orderNames()).toEqual(["1. DEV", "2. QA", "3. alpha-UAT", "4. alpha-PERF", "5. PROD"]);
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Lifecycle could not be saved");
    expect(await orderNames()).toEqual(["1. DEV", "2. QA", "3. alpha-UAT", "4. alpha-PERF", "5. PROD"]);
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await orderNames()).toEqual(["1. DEV", "2. QA", "3. alpha-UAT", "4. PROD"]);
    expect(screen.getByRole("button", { name: "Edit lifecycle" })).toBeInTheDocument();
    expect(state.stageCalls).toEqual([]);
  });

  it("shows an empty lifecycle and attaches the first stage", async () => {
    const user = userEvent.setup();
    state.lifecycles[""] = ["PROD"];
    renderApp("/admin/lifecycle");
    expect(await screen.findByText("No stages before the release stage")).toBeInTheDocument();
    expect(await orderNames()).toEqual(["1. PROD"]);
    await rowOf("DEV");
    await user.click(screen.getByRole("button", { name: "Edit lifecycle" }));
    await user.click(screen.getByRole("button", { name: "Attach" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("The lifecycle was saved.")).toBeInTheDocument();
    expect(state.lifecycles[""]).toEqual(["DEV", "PROD"]);
  });

  it("shows loading, empty and error-with-retry states", async () => {
    const user = userEvent.setup();
    state.brokenStages = ["stages", "lifecycle"];
    renderApp("/admin/lifecycle");
    expect(screen.getAllByText("Loading…").length).toBeGreaterThan(0);
    const alerts = await screen.findAllByRole("alert");
    expect(alerts.map((a) => a.textContent).join(" ")).toMatch(/Stages unavailable.*Lifecycle unavailable|Lifecycle unavailable.*Stages unavailable/);
    expect(screen.getByRole("button", { name: "Create stage" })).toBeDisabled();
    state.brokenStages = [];
    state.stages = [];
    for (const retry of screen.getAllByRole("button", { name: "Retry" })) await user.click(retry);
    expect(await screen.findByText("No stages yet")).toBeInTheDocument();
    expect(await orderNames()).toEqual(["1. DEV", "2. QA", "3. PROD"]);
    expect(within(await stagesRegion()).getByRole("button", { name: "Create stage" })).toBeEnabled();
  });

  it("speaks Dutch", async () => {
    renderApp("/admin/lifecycle", "nl");
    expect(await screen.findByRole("heading", { level: 1, name: "Fasen & levenscyclus" })).toBeInTheDocument();
    expect(await screen.findByRole("heading", { level: 2, name: "Globale levenscyclus" })).toBeInTheDocument();
  });
});
